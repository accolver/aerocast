# Currency, stock and crypto prices

Type `EUR`, `25 USD to JPY` or `10 CAD in GBP` in the launcher. Inline
conversions only read memory. The subtitle shows the date of the ECB reference
rates. **Search Currencies** lists the same rates by name or code. Press Enter
on a result to copy the value.

**Settings → Calculator → Stock & Crypto Markets** toggles `builtin.stocks`.
Turning it off removes Search Stocks and disables cached inline crypto quotes.
FX conversions have a separate refresh policy.

```toml
[search]
default-currency = "USD"
currency-refresh = "off" # off, manual or daily
```

- **off** (default): use the bundled December 24, 2026 table. No FX requests
  or disk cache access.
- **manual**: type `refresh` inside **Search Currencies** to fetch the latest
  ECB reference rates from `https://api.frankfurter.dev/v1/latest`. This sends
  no search text or amounts. A successful refresh lists the updated rates.
- **daily**: also check on the first nonempty currency or stock search each
  UTC day. Failed checks keep the previous rates; type `refresh` to retry.
  A successful check is remembered across restarts.

Both enabled modes load `aerocast/rates-v1.json` under the OS cache directory
in the background. Until a complete, valid table is available, the launcher
uses the bundled rates. Reference rates may lag on weekends and holidays.

## Stocks and cryptocurrency

**Search Stocks** sends the view's query and listing symbols to Yahoo Finance.
Try `AAPL`, `Bitcoin`, `BTC` or `BTC-USD`. Use the `-USD` suffix for a direct
crypto quote without additional stock matches. Supported crypto symbols are
BTC, ETH, SOL, XRP, DOGE, ADA, LTC, BNB, USDT and USDC. Prices may be delayed.
Conversions use the same dated FX table as the calculator.

Once you fetch a coin, type `0.25 BTC to EUR` or `ETH` inline for its last
known price. Reopen **Search Stocks** and search for that coin to update it.
The timestamp in the inline subtitle identifies the quote. With refresh off,
crypto quotes last for the current session. With manual or daily refresh,
the latest USD quote per coin is also saved in the offline cache. Stock
queries, stock prices and calculator expressions are not stored there.

Network requests require `curl` and run on the cancellable search worker.
Each request has a four-second curl timeout and a 256 KiB response limit.
