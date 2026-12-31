// Compiled by Windows PowerShell's Add-Type. No paths or user data enter this helper.
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Windows.Forms;

public static class AeroCastCapture
{
    [DllImport("user32.dll")]
    private static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    public static void Run(bool region)
    {
        // Keep pointer positions and GDI source coordinates in the same physical pixels.
        if (SetThreadDpiAwarenessContext(new IntPtr(-4)) == IntPtr.Zero) // PER_MONITOR_AWARE_V2
            throw new InvalidOperationException();
        Rectangle screen = Screen.PrimaryScreen.Bounds;
        Rectangle area = screen;
        if (region)
        {
            using (var picker = new Picker(screen))
            {
                if (picker.ShowDialog() != DialogResult.OK)
                    return;
                area = picker.Selection;
                area.Offset(screen.Location);
            }
            // Wait for the picker to leave the compositor before sampling the selection.
            System.Threading.Thread.Sleep(150);
        }
        if (area.Width <= 0 || area.Height <= 0 || !screen.Contains(area)
            || (long)area.Width * area.Height > 64 * 1024 * 1024)
            throw new InvalidOperationException();

        using (var bitmap = new Bitmap(area.Width, area.Height, PixelFormat.Format24bppRgb))
        using (var png = new MemoryStream())
        {
            using (Graphics graphics = Graphics.FromImage(bitmap))
                graphics.CopyFromScreen(area.Location, Point.Empty, area.Size);
            bitmap.Save(png, ImageFormat.Png);
            if (png.Length > 64 * 1024 * 1024)
                throw new InvalidOperationException();
            png.WriteTo(Console.OpenStandardOutput());
        }
    }

    private sealed class Picker : Form
    {
        private Point? origin;
        internal Rectangle Selection { get; private set; }

        internal Picker(Rectangle screen)
        {
            Text = "AeroCast - Select a region";
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            Bounds = screen;
            TopMost = true;
            ShowInTaskbar = false;
            DoubleBuffered = true;
            BackColor = Color.Black;
            Opacity = 0.35;
            Cursor = Cursors.Cross;
            Shown += delegate { Activate(); };
            Deactivate += delegate {
                if (DialogResult == DialogResult.None) DialogResult = DialogResult.Cancel;
            };
            KeyDown += (sender, e) => {
                if (e.KeyCode == Keys.Escape) DialogResult = DialogResult.Cancel;
            };
            MouseDown += (sender, e) => {
                if (e.Button == MouseButtons.Left) origin = e.Location;
                else DialogResult = DialogResult.Cancel;
            };
            MouseMove += (sender, e) => {
                if (origin.HasValue)
                {
                    Selection = AreaTo(e.Location);
                    Invalidate();
                }
            };
            MouseUp += (sender, e) => {
                if (!origin.HasValue || e.Button != MouseButtons.Left) return;
                Selection = AreaTo(e.Location);
                DialogResult = Selection.Width > 0 && Selection.Height > 0
                    ? DialogResult.OK : DialogResult.Cancel;
            };
            Paint += (sender, e) => {
                if (origin.HasValue) e.Graphics.DrawRectangle(Pens.White, Selection);
                else e.Graphics.DrawString("Drag to capture   /   Esc to cancel",
                    SystemFonts.MessageBoxFont, Brushes.White, 20, 20);
            };
        }

        private Rectangle AreaTo(Point end)
        {
            Point start = origin.Value;
            return Rectangle.Intersect(ClientRectangle, Rectangle.FromLTRB(
                Math.Min(start.X, end.X), Math.Min(start.Y, end.Y),
                Math.Max(start.X, end.X), Math.Max(start.Y, end.Y)));
        }
    }
}
