# 东方财富 (Eastmoney) HTTP 行情 API — 实测参考

> 读者：要改 `crates/eastmoney` 解析的人。
> 什么时候看它：字段含义不明、解析失败、接口返回变了。
> 最后核实：2026-12-19（分时与日 K 的当前结果见 §4、§5）。

Unless a later date is shown, statements below come from real `curl` calls made from
macOS on **2026-12-02** (Asia/Shanghai). Anything not actually observed is marked
**NOT VERIFIED** — it is not guessed. Response bodies are trimmed to the relevant fields.

Client: `curl 8.7.1 (x86_64-apple-darwin26.0)`, plain HTTP/1.1, no `ut` unless stated.

## 0. Status summary

| # | Capability | Endpoint | Status |
|---|------------|----------|--------|
| 1 | Realtime single quote | `push2.eastmoney.com/api/qt/stock/get` | **VERIFIED** (600519, 3 variants) |
| 2 | Batch quote | `push2.eastmoney.com/api/qt/ulist.np/get` | **BLOCKED on 2026-12-02**; client-side fallback verified on 2026-12-19 |
| 3 | Intraday 分时 | `push2.eastmoney.com/api/qt/stock/trends2/get` | **VERIFIED** (600519, 2026-12-19; 000001 index, 2026-12-27) |
| 4 | Daily K-line | `push2his.eastmoney.com/api/qt/stock/kline/get` | **VERIFIED** (600519, `fqt=0/1/2`, 2026-12-19) |
| 5 | Stock and index search | `searchapi.eastmoney.com/api/suggest/get` | **VERIFIED** (10 stock queries; 7 index queries on 2026-12-27) |

Between 14:56 and 15:01 local the `push2*` API paths answered normally; from ~15:02 onward
every `/api/qt/...` request was dropped at the edge (see §7.1). Search is a different host
and kept working throughout.

## 0.1 Blocking note

From **~15:02** local, every request to `push2.eastmoney.com`, `push2his.eastmoney.com` and
`push2delay.eastmoney.com` under `/api/qt/...` returned
`curl: (52) Empty reply from server` with HTTP status `000`. The block did **not** clear
after 15 minutes of complete silence, and was still failing on sparse probes at 15:35:53
and 15:40:53. It is path-scoped, not network-scoped: in the same minute
`https://push2.eastmoney.com/` returned **404** (server answering) and
`https://searchapi.eastmoney.com/...` returned **200**.

During that 2026-12-02 session, capabilities 2 (batch `ulist.np`/`clist`), 3 (`trends2`)
and 4 (`kline`) were unverified. Sections 4 and 5 record the successful 2026-12-19
rechecks. The raw batch endpoint remains unverified because the client can fall back to
per-symbol requests.

Data collection was stopped at **15:43** at the lead's request, to avoid prolonging the block.
No requests were issued after that point.

## 1. Conventions (verified)

### 1.1 `secid` = `<market>.<code>`

The market prefix is **not** something to hardcode by exchange — it is returned verbatim by
the search API in the `QuoteID` field, which is exactly the `secid` value:

| Instrument | Search `QuoteID` (= secid) | market prefix |
|---|---|---|
| 贵州茅台 600519 (SH) | `1.600519` | 1 |
| 沪深300ETF 510300 (SH fund) | `1.510300` | 1 |
| 平安银行 000001 (SZ) | `0.000001` — prefix `0` by the SZ rule; **this specific quote was blocked, never returned 200** | 0 |
| 宁德时代 300750 (SZ ChiNext) | `0.300750` | 0 |
| 艾融软件 920799 (BJ) | `0.920799` | **0** |
| 腾讯 00700 (HK) | `116.03750` | 116 |
| Apple AAPL (US/NASDAQ) | `105.AAPL` | 105 |

So: **1 = Shanghai, 0 = Shenzhen and Beijing**, 116 = HK, 105/107 = US venues (both observed;
105 = NASDAQ, 107 = AMEX). Prefix `0` for Shenzhen and Beijing is confirmed empirically by
`0.300750` and `0.920799`; the `1.600519` / `1.510300` SH side likewise.
Beijing is *not* a separate prefix — it shares `0` with Shenzhen and is distinguished by
`SecurityType=27` / `SecurityTypeName=京A` in search results.

Note: Beijing codes were renumbered to the `920xxx` range. Querying `830799` in search now
returns `920799 艾融软件` (`Classify: NEEQ`), and `835185 → 920185`, `430047 → 920047`.
The old 8xxxxx/4xxxxx codes are no longer returned.

### 1.2 `ut` is optional (verified)

`stock/get` returned HTTP 200 and `"rc":0` with **no `ut` parameter at all**:
`...?secid=1.600519&fields=f43,...` → 200. Adding
`ut=fa5fd1943c7b386f172d6893dbfba10b` changed nothing observable. The search endpoint also
returned 200 with the `token` parameter removed entirely.

### 1.3 Price scaling — `fltt` is the switch (the important part)

Same stock, same instant, two requests. Without `fltt` the numbers are integers scaled by
100; with `fltt=2` they are already-divided decimals. **Nothing else changes the scaling.**

| field | no `fltt` (integer) | `fltt=2` (float) | divider (no-fltt mode) |
|---|---|---|---|
| f43 last | `148178` | `1481.78` | /100 |
| f46 open | `147058` | `1470.58` | /100 |
| f44 high | `149474` | `1494.74` | /100 |
| f45 low | `146200` | `1462.0` | /100 |
| f60 prev close | `148106` | `1481.06` | /100 |
| f169 change amt | `72` | `0.72` | /100 |
| f170 change pct | `5` | `0.05` | /100 (i.e. 5 → 0.05 %) |
| f168 turnover % | `32` | `0.32` | /100 (i.e. 32 → 0.32 %) |
| f47 volume | `39828` | `39828` | **never divided** |
| f48 amount | `5897556354.0` | `5897556354.0` | **never divided** |

Verification that the divider is exactly 100 (not 1000): all eight price/percent fields match
`integer/100 == fltt2_float` exactly, and the arithmetic is self-consistent —

```
1481.78 - 1481.06 = 0.72        == f169/100
0.72 / 1481.06 * 100 = 0.0486%  == f170/100 = 0.05
39828 手 * 100 shares * 1480.76 avg = 5.8976e9 == f48
```

A second sample 5 minutes earlier agreed: `f43=148610 (1486.10)`, `f60=148106 (1481.06)`,
`f169=504 (5.04)`, `f170=34 (0.34 %)`.

**`invt` does not affect scaling.** With `invt=2` and no `fltt`, values came back as
integers identical to the no-parameter case (`f43=148178`). What `invt` actually does was
not determined — the only thing proven is that it never changes the divisor.

Recommendation: send **`fltt=2`** and consume decimals directly; skip manual division.

### 1.4 Units (verified against each other)

* `f47` volume is in **手 / lots (1 手 = 100 shares)**, plain integer.
* `f48` amount is in **CNY yuan**, a float with `.0` suffix — not 万元, not 亿元.
* `f170` / `f168` are **percent values**, not fractions (`0.05` means 0.05 %).
* `f170` is rounded to 2 decimals, so it can read `0.00` for a tiny move — use
  `(f43-f60)/f60` if you need precision.

## 2. Realtime single quote — VERIFIED

```
GET https://push2.eastmoney.com/api/qt/stock/get?secid=1.600519&fields=f43,f57,f58,f60,f46,f44,f45,f169,f170,f47,f48,f168&fltt=2
```

| param | required | value / meaning |
|---|---|---|
| `secid` | yes | `<market>.<code>`, e.g. `1.600519` |
| `fields` | yes | comma-separated `fNN`, e.g. `f43,f57,f58`; always supplied in every call I made (omitting it was not tested) |
| `fltt` | no | `2` → decimal floats; omit → integers ×100 |
| `invt` | no | no effect on scaling observed |
| `ut` | **no** | not required |

Real response (HTTP 200, 15:01 local, trimmed):

```json
{"rc":0,"rt":4,"svr":175648169,"lt":1,"full":1,"dlmkts":"","dsc":"0",
 "data":{"f43":1481.78,"f44":1494.74,"f45":1462.0,"f46":1470.58,"f47":39828,
         "f48":5897556354.0,"f57":"600519","f58":"贵州茅台","f60":1481.06,
         "f168":0.32,"f169":0.72,"f170":0.05}}
```

Envelope: `rc` (0 = OK), `rt`, `svr`, `lt`, `full`, `dlmkts`, `dsc`, then `data`.

| field | meaning | scale (no `fltt`) |
|---|---|---|
| f43 | latest price | /100 |
| f44 | high | /100 |
| f45 | low | /100 |
| f46 | open | /100 |
| f47 | volume (手) | — |
| f48 | amount (yuan) | — |
| f57 | code (string) | — |
| f58 | name (string) | — |
| f60 | previous close | /100 |
| f168 | turnover rate % | /100 |
| f169 | change amount | /100 |
| f170 | change pct | /100 |

### 2.1 Observation time (requested, not re-verified)

On 2026-12-21 this network still got HTTP 000 from `push2.*`, so the timestamp
fields could not be re-observed here. The client now also asks for `f86` and
`f124`; public field maps describe `f86` as the update time (`YYYYMMDDHHMM`)
and `f124` as the last trade time (epoch seconds/milliseconds or an ISO-like
string). `crates/eastmoney` prefers `f124` for staleness (a suspended stock's
update time can be fresh while its last trade is old), accepts those shapes when
present and **falls back to local receipt time** when they are missing or
unparseable, which is the old behavior. If a later probe confirms the fields,
record the raw values here; until then treat the Eastmoney observation time as
best-effort.

## 3. Batch quote — **NOT VERIFIED (blocked)**

Attempted `https://push2.eastmoney.com/api/qt/ulist.np/get` and
`.../api/qt/clist/get` with `secids=1.600519,...`, `fields=...`, `fltt=2`.
**Every request returned curl exit 52 "Empty reply from server" (HTTP 000).** No 200 was
ever obtained, so the parameter set, the maximum secids per request, and per-field scaling
for this endpoint **cannot be stated from evidence and are deliberately omitted here.**
There is no confirmation that 1/10/30/50/100 secids work.

## 4. Intraday 分时 — **VERIFIED**

On **2026-12-19**, the daemon's `trends2/get` request for 600519 returned a non-empty
minute series on macOS. The response passed the existing `IntradayData` timestamp and
sanitisation checks. The earlier 2026-12-02 probes used the same parameters (`secid`,
`fields1=f1`, `fields2=f51,f53`, `ndays=1`, `iscr=0`) but returned HTTP 000.

On **2026-12-27**, the same endpoint returned 241 minute rows for 上证指数 `1.000001`,
but its `data` object contained only `code`, `decimal`, `market`, `name`, `status`, `trends`
and `type`: there was no `preClose`. Index intraday requests therefore read the previous
close from this provider's `stock/get` snapshot and pass it to the trends parser.

## 5. Daily K-line — **VERIFIED**

On **2026-12-19**, `push2his.eastmoney.com/api/qt/stock/kline/get` returned non-empty
600519 daily series for `fqt=0`, `fqt=1` and `fqt=2`. The client validated the requested
adjustment and returned the requested 20 most recent bars.

A raw response to `beg=0&end=20500101&lmt=20` contained 2441 bars. `lmt` therefore cannot
be relied on as the client-visible limit with that date range. `KlineData::keep_latest`
now enforces the limit after both provider responses and cache fallback. The historical
2026-12-02 attempts returned HTTP 000 and did not establish this behavior.

## 6. Stock and index search — VERIFIED

```
GET https://searchapi.eastmoney.com/api/suggest/get?input=%E8%8C%85%E5%8F%B0&type=14&token=D43BF722C8E33BDC906FB84D85E326E8&count=10
```

| param | required | value / meaning |
|---|---|---|
| `input` | yes | Chinese name **or** numeric code; **must be percent-encoded** |
| `type` | yes | `14` worked for every query tried |
| `count` | no | max rows returned; `TotalCount` is independent of it; observed server cap is 100 |
| `token` | **no** | returned 200 with it removed |

Chinese **must** be URL-encoded: a raw UTF-8 request line
(`...?input=茅台&...`) returns **HTTP 400** with a Tomcat error page; the percent-encoded
form (`input=%E8%8C%85%E5%8F%B0`) returns 200. Use `curl --data-urlencode`.

Response (trimmed), one row per security:

```json
{"QuotationCodeTable":{
  "Data":[{"Code":"600519","Name":"贵州茅台","PinYin":"GZMT","ID":"6005191","JYS":"2",
           "Classify":"AStock","MarketType":"1","SecurityTypeName":"沪A","SecurityType":"1",
           "MktNum":"1","TypeUS":"2","QuoteID":"1.600519","UnifiedCode":"600519",
           "InnerCode":"46077278941243"}],
  "Status":0,"Message":"成功","TotalCount":1,"BizCode":"","BizMsg":""}}
```

| field | meaning |
|---|---|
| `Code` | security code (`600519`) |
| `Name` | Chinese name (`贵州茅台`) |
| `QuoteID` | **is the `secid`** for `push2` (`1.600519`) — use this, don't rebuild it |
| `MktNum` | market number: `1`=SH, `0`=SZ **and BJ**, `116`=HK, `105`/`107`=US, `90`=sector, `185`=XETR |
| `Classify` | `AStock`, `23` (科创板), `Index`, `HK`, `UsStock`, `Fund`, `NEEQ` (Beijing), `XETR`, `BK` (sector); 北证50 returns `34` |
| `SecurityType` | `1`=沪A, `2`=深A, `5`=指数, `25`=科创板, `27`=京A, `6`=港股, `8`=基金, `20`/`7`=美股, `9`=板块, `53`=德股 |
| `SecurityTypeName` | human label: `沪A`, `深A`, `京A`, `科创板`, `指数`, `港股`, `美股`, `基金`, `板块` |
| `JYS` | exchange/venue code: `2`=SSE, `23`=STAR, `80`=SZSE, `81`=BSE, `HK`, `NASDAQ`, `AMEX` |
| `TotalCount` | total matches, may far exceed the rows returned (`宁德` → 203 hits, 10 rows) |

**Supported instruments vs other markets:** keep A-shares (`Classify == "AStock"` or
`SecurityType` in {1,2,25,27}) and mainland indices (`Classify == "Index"` or `SecurityType == 5`)
in the supported SH `000xxx`, SZ `399xxx` and BJ `899xxx` code families.
Verified that "宁德" returns one `AStock` (`0.300750`, `深A`) plus HK warrants under
`Classify: HK` / `MktNum: 116`; "苹果" returns `UsStock` (`105.AAPL`), a German listing
(`185.APC`, `XETR`) and a sector (`90.BK0666`); `510300` returns `Classify: Fund`,
`MktNum: 1`, `SecurityType: 8`. STAR listings such as 中芯国际 `1.688981` and
九号公司 `1.689009` instead return `Classify: 23`, `SecurityType: 25`, `SecurityTypeName: 科创板`;
they must not be filtered by the `AStock` rule alone.

On 2026-12-27, the `银行` query returned 20/50/100 rows for `count=20/50/100`, while both
`count=100` and `count=200` capped at 100 rows. The 100-row response contained 39 A-shares.
The client requests 100 and applies no additional local result limit or reordering. Desktop and
CLI searches use this endpoint when Eastmoney is the selected quote source; an explicit search
source (or selecting Sina) uses the Sina suggestion endpoint instead.

On 2026-12-27, searches returned 上证指数 `1.000001`, 中证500 `1.000905` and `0.399905`,
创业板指 `0.399006`, all with `Classify: Index` / `SecurityType: 5`. 北证50 `0.899050`
instead has `Classify: 34`, `SecurityType: 5`, `JYS: 34`; `JYS` distinguishes its Beijing
market from Shenzhen despite the shared `0.` secid prefix.

No match → HTTP 200 with `"Data":null` and `"TotalCount":0` (not an error, not an empty array):

```json
{"QuotationCodeTable":{"Data":null,"Status":0,"Message":"成功","TotalCount":0,"BizCode":"","BizMsg":""}}
```

Verified inputs: `茅台`, `宁德`, `600519`, `300750`, `苹果`, `510300`, `830799`, `835185`,
`430047`, `zzzqqqxx`; indices verified on 2026-12-27: `上证指数`, `中证500`, `创业板指`,
`北证50`, `科创50`, `沪深300`, `深证成指`.

## 7. Gotchas

### 7.1 `push2*` `/api/qt/*` became unreachable — measured

Timeline (local time):

| window | behaviour |
|---|---|
| 14:56–15:01 | first request OK; subsequent bursts → ~50 % "empty reply", successes ~30 s apart |
| 15:02 onward | **100 % HTTP 000**, sustained |
| 15:13–15:14 | still 000 after a 7-minute idle period |
| 15:29–15:40 | still 000 after a 15-minute total silence; sparse probes at 15:35:53 and 15:40:53 also 000 |

Failure signature is always the same: TLS handshake completes (TLSv1.3, ALPN → http/1.1),
the request is sent, then **`curl: (52) Empty reply from server`** with `%{http_code}=000` in
0.08–0.3 s. That is not a timeout and not a 4xx/5xx.

Controls that prove the block is path-scoped, not network-scoped (same host, same minute):

```
GET https://push2.eastmoney.com/                      -> 404          (server answering)
GET https://push2.eastmoney.com/api/qt/stock/get?...  -> 000 empty    (dropped)
GET https://searchapi.eastmoney.com/api/suggest/get.. -> 200 JSON     (unaffected)
```

Ruled out by direct test: IPv4 vs IPv6 (`-4`/`-6`), all three rotating edge IPs
(`101.226.30.206`, `43.144.251.121`, `47.112.165.11`, pinned via `--resolve`), HTTP/2 with
`--compressed`, browser `User-Agent` + `Referer: https://quote.eastmoney.com/` + full
`Sec-Fetch-*` set, plain `http://` on port 80, and a different TLS stack (Python `urllib`
→ `RemoteDisconnected`). All identical failures. Different `secid`s (A-share, index, HK, US)
failed identically, so it is the path, not the security.

Practical advice: keep concurrency at 1 and space requests several seconds apart. Whether
rapid retries *extend* the block was not proven — what is proven is that neither retrying
nor 15 minutes of silence restored access within the session.

`ut` / `Referer` / `User-Agent` are **not** required (proven by the 200s obtained with plain
`curl` defaults and no `ut`).

### 7.2 Other

* **Use `fltt=2`.** Otherwise every price-like field needs `/100` and it is easy to divide
  `f47`/`f48` by accident — those are never scaled.
* `f170` is 2-decimal rounded; recompute from `f43`/`f60` for exact percentages.
* `f47` is **手 (100 shares)**, `f48` is **yuan** — mixing them silently corrupts VWAP.
* Chinese in query strings must be percent-encoded or you get a **400** (Tomcat HTML page,
  not JSON).
* `token=` on search is decorative — it worked when removed.
* Don't derive the `secid` prefix from "6xxxxx = Shanghai": Beijing codes are `920xxx` with
  prefix `0`. Take `QuoteID` from the search response instead.
* Search `Data` is `null` (not `[]`) when nothing matches — null-check before iterating.
* Not tested (all probes blocked, §7.1): what `stock/get` returns for a nonexistent or
  suspended `secid`, and whether `data` becomes `null` or `rc` turns non-zero. Do not assume
  either shape.

## 8. Verification log

Times are Asia/Shanghai, taken from `date` at request time. `000` = curl exit 52, empty reply.
`~` marks a time inferred to the minute (the command did not print a timestamp).

| Endpoint | URL used | HTTP | Time (2026-12-02) | Observation |
|---|---|---|---|---|
| `stock/get` | `https://push2.eastmoney.com/api/qt/stock/get?secid=1.600519&fields=f43,f57,f58,f60,f46,f44,f45,f169,f170,f47,f48,f168` | 200 | 14:56:03 | integers ×100; **no `ut` needed**; f43=148610 |
| `stock/get` | same + `&invt=2` | 200 | 15:01:24 | integers again — `invt` does not rescale |
| `stock/get` | same + `&fltt=2` | 200 | ~15:01:50 | decimals; f43=1481.78, f168=0.32 |
| `stock/get` | `...&secid=0.000001` (SZ) | 000 | 15:06:15 | 12 tries, all empty reply |
| `stock/get` | `...&secid=1.000001` / `116.00700` / `105.AAPL` | 000 | ~15:33 | index, HK, US all dropped → path-scoped |
| `stock/get` | `https://push2.eastmoney.com/` (control) | 404 | ~15:31 | server reachable; only `/api/qt/*` dropped |
| `ulist.np/get` | `https://push2.eastmoney.com/api/qt/ulist.np/get?secids=...` | 000 | ~15:32 | never obtained a 200 |
| `clist/get` | `https://push2.eastmoney.com/api/qt/clist/get?pn=1&pz=3&...&fs=m:1+t:2&fields=f12,f13,f14,f2` | 000 | ~15:14 | dropped |
| `trends2/get` | `https://push2.eastmoney.com/api/qt/stock/trends2/get?secid=1.600519&fields1=f1&fields2=f51,f53&ndays=1&iscr=0` | 000 | ~15:14 | dropped |
| `kline/get` | `https://push2his.eastmoney.com/api/qt/stock/kline/get?secid=1.600519&...&klt=101&fqt=0&lmt=3` | 000 | ~15:15 | dropped |
| `stock/get` | `https://push2delay.eastmoney.com/api/qt/stock/get?secid=1.600519&fields=f43,f58` | 000 | ~15:15 | dropped (worked once at 14:57) |
| `suggest/get` | `https://searchapi.eastmoney.com/api/suggest/get?input=%E8%8C%85%E5%8F%B0&type=14&token=...&count=10` | 200 | 15:05:28 | 1 row, `1.600519`, `沪A` |
| `suggest/get` | `...input=%E5%AE%81%E5%BE%B7...&count=10` | 200 | 15:05:30 | 10 rows, `TotalCount=203`; AStock + HK mix |
| `suggest/get` | `...input=600519...` | 200 | 15:05:32 | code lookup works |
| `suggest/get` | `...input=300750...` | 200 | 15:05:34 | `0.300750`, `深A` |
| `suggest/get` | `...input=%E8%8B%B9%E6%9E%9C&count=6` | 200 | 15:05:44 | `105.AAPL` UsStock, `185.APC` XETR, `90.BK0666` BK |
| `suggest/get` | `...input=510300...` | 200 | 15:05:46 | `Classify: Fund`, `1.510300` |
| `suggest/get` | `...input=zzzqqqxx...` | 200 | 15:05:48 | `Data:null`, `TotalCount:0` |
| `suggest/get` | `...input=830799` / `835185` / `430047` | 200 | ~15:06 | renumbered to `920799`/`920185`/`920047`, `京A`, prefix `0` |
| `suggest/get` | `?input=茅台&...` (raw UTF-8, no encoding) | **400** | ~15:18 | Tomcat HTML error page — must percent-encode |
| `suggest/get` | `?input=%E8%8C%85%E5%8F%B0&...` | 200 | ~15:18 | same data as with `--data-urlencode` |
| `suggest/get` | `...&type=14` **without** `token` | 200 | ~15:18 | token is optional |
| `stock/get` | `https://push2.eastmoney.com/api/qt/stock/get?secid=1.600519&fields=f43,f58` | 000 | 15:35:53 | sparse idle probe — still blocked after 15 min of silence |
| `stock/get` | same URL, sparse idle probe | 000 | 15:40:53 | still blocked; collection stopped at 15:43, no further requests issued |

Totals: roughly 10 `push2*` responses returned 200 — **all of them between 14:56:03 and
~15:01:50**. Every `push2*` request from 15:02 onward (≈40 attempts, curl retries included)
returned `000`. All `searchapi` calls returned 200, except the deliberately un-encoded
Chinese URL which returned 400. No request was issued after 15:40:53.
