//! Inspect and receive from the *same* offer. Separate `wl-paste` invocations
//! could read an intervening password-manager selection after checking MIME.
use super::*;
use std::{
    io::Read,
    os::{fd::AsFd, unix::net::UnixStream},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop, event_created_child,
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_device,
    ext_data_control_manager_v1::ExtDataControlManagerV1 as Ext,
    ext_data_control_offer_v1 as ext_offer,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_device,
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Wlr,
    zwlr_data_control_offer_v1 as wlr_offer,
};

#[derive(Default)]
struct State {
    seat: Option<wl_seat::WlSeat>,
    ext: Option<Ext>,
    wlr: Option<Wlr>,
    types: Vec<String>,
    selected_types: Vec<String>,
    pending: Option<Offer>,
    finished: bool,
}
enum Offer {
    Ext(ext_offer::ExtDataControlOfferV1),
    Wlr(wlr_offer::ZwlrDataControlOfferV1),
}
delegate_noop!(State:ignore wl_seat::WlSeat);
delegate_noop!(State:ignore Ext);
delegate_noop!(State:ignore Wlr);
impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name, interface, ..
        } = e
        {
            match interface.as_str() {
                "wl_seat" if s.seat.is_none() => s.seat = Some(r.bind(name, 1, q, ())),
                "ext_data_control_manager_v1" => s.ext = Some(r.bind(name, 1, q, ())),
                "zwlr_data_control_manager_v1" => s.wlr = Some(r.bind(name, 1, q, ())),
                _ => {}
            }
        }
    }
}

macro_rules! protocol{
    ($device:ident,$d:ident,$offer:ident,$o:ident,$variant:ident)=>{
        impl Dispatch<$device::$d,()> for State{
            event_created_child!(State,$device::$d,[0=>($offer::$o,())]);
            fn event(s:&mut Self,_:&$device::$d,e:$device::Event,_:&(),_:&Connection,_:&QueueHandle<Self>){
                match e {
                    $device::Event::DataOffer{..}=>s.types.clear(),
                    $device::Event::Selection{id}=>{
                        if let Some(previous)=s.pending.take(){previous.destroy();}
                        s.pending=id.map(Offer::$variant);
                        s.selected_types=std::mem::take(&mut s.types);
                    }
                    $device::Event::Finished=>s.finished=true,
                    $device::Event::PrimarySelection{id:Some(o)}=>o.destroy(),
                    _=>{}
                }
            }
        }
        impl Dispatch<$offer::$o,()> for State{
            fn event(s:&mut Self,_:&$offer::$o,e:$offer::Event,_:&(),_:&Connection,_:&QueueHandle<Self>){
                if let $offer::Event::Offer{mime_type}=e{s.types.push(mime_type);}
            }
        }
    }
}
protocol!(
    ext_device,
    ExtDataControlDeviceV1,
    ext_offer,
    ExtDataControlOfferV1,
    Ext
);
protocol!(
    wlr_device,
    ZwlrDataControlDeviceV1,
    wlr_offer,
    ZwlrDataControlOfferV1,
    Wlr
);

impl Offer {
    fn destroy(self) {
        match self {
            Self::Ext(o) => o.destroy(),
            Self::Wlr(o) => o.destroy(),
        }
    }
    fn receive(&self, conn: &Connection, mime: &str, cap: usize) -> Result<Zeroizing<Vec<u8>>> {
        let (mut input, out) = UnixStream::pair()?;
        input.set_read_timeout(Some(Duration::from_secs(1)))?;
        match self {
            Self::Ext(o) => o.receive(mime.into(), out.as_fd()),
            Self::Wlr(o) => o.receive(mime.into(), out.as_fd()),
        }
        drop(out);
        conn.flush()?;
        let mut data = Zeroizing::new(Vec::new());
        let mut buf = Zeroizing::new([0; 8192]);
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            let n = input.read(&mut *buf)?;
            if n == 0 {
                return Ok(data);
            }
            if data.len() + n > cap {
                break;
            }
            data.extend_from_slice(&buf[..n]);
        }
        Err("clipboard transfer exceeded limit".into())
    }
}

pub(super) fn run(watch: &dyn Watch, p: &Policy) -> Result<()> {
    let conn = Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue::<State>();
    let q = queue.handle();
    let mut s = State::default();
    let _registry = conn.display().get_registry(&q, ());
    queue.roundtrip(&mut s)?;
    let seat = s.seat.as_ref().ok_or("missing seat")?;
    if let Some(m) = &s.ext {
        m.get_data_device(seat, &q, ());
        watch.status("ext-data-control-v1; source unknown");
    } else if let Some(m) = &s.wlr {
        m.get_data_device(seat, &q, ());
        watch.status("wlr-data-control; source unknown");
    } else {
        return Err("missing data-control".into());
    }
    // Do not import the pre-existing selection on startup or unlock.
    queue.roundtrip(&mut s)?;
    if let Some(o) = s.pending.take() {
        o.destroy();
    }
    while current(watch, p) && !s.finished {
        std::thread::sleep(Duration::from_millis(150));
        queue.roundtrip(&mut s)?;
        if let Some(o) = s.pending.take() {
            if current(watch, p)
                && let Some(mime) = choose(&s.selected_types)
                && let Ok(data) = o.receive(&conn, mime, p.cap)
                && let Some(text) = decode(mime, &data, p.cap)
            {
                watch.submit(p, None, Zeroizing::new(text));
            }
            o.destroy();
        }
    }
    Ok(())
}
