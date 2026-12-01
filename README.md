# rigi-tui

Rigi TV (com.litvibes / Rigi TV Android app) ke streaming ke liye terminal client.
Reverse-engineered protocol par based — sirf streaming: guest/OTP login → series browse → episodes → playback.

## Login: pehle se guest

App start karte hi **silent guest login** ho jaata hai — koi phone number ya OTP nahi chahiye
(official app bhi pehli baar aise hi karta hai). Guest session se server jo free content
detarta hai wahi milega.

- Guest mode: series browse + server ke free episodes play
- Apne registered account ke liye (optional): Series screen par `p` dabao → phone + OTP login
  (login ke baad account entitlements apply hoti hain)
- Guest pe wapas: `l`
- Session expire (401) par app khud dobara guest login kar leti hai

## Termux (Android)

Prebuilt binary (koi build nahi — ~15MB download):

```sh
pkg update -y
curl -L -o r.tgz https://github.com/burpyaura/rigi-tui/releases/latest/download/rigi-tui-aarch64-android.tar.gz
tar xzf r.tgz && chmod +x rigi-tui
./rigi-tui
```

- **mpv ki zaroorat nahi** — app by default aapke phone ke installed video player ko
  chalaati hai (MovieBox / ExoPlayer / VLC — jo bhi default ho).
- `pkg install termux-am` zaroori hai (Android `am` launcher ke liye).
- Lambi playback ke dauran `termux-wake-lock` chala lo.
- Player bahar khulta hai — playback khatam hone par TUI par wapas aakar `q` dabao.

### Player backends

| Backend | Kya karta hai | Kab use karein |
|---|---|---|
| `system` | Phone ka default player (`am start` se VIEW intent) | **Default** — phone par sabse reliable |
| `mpv-android` | mpv-android APK (`is.xyz.mpv`) | Fullscreen + hardware decode chahiye ho |
| `x11` | Termux:X11 + `mpv-x` | X11 window chahiye |
| `mpv` | Local `mpv` (desktop par perfect) | Desktop; **Termux par sirf audio** |

- Backend badalne ke liye Playing screen par **`v`** dabao (cycle hota hai).
- Ya shuru mein choose karo: `./rigi-tui --player mpv-android`
- Ya env var: `RIGI_TUI_PLAYER=system ./rigi-tui`
- Priority: `--player` > `RIGI_TUI_PLAYER` > auto-detect.

> **Note:** Termux ka official `mpv` build video output ke bina banta hai
> (`-Dgl=disabled -Dx11=disabled -Dvulkan=disabled ...`). Isliye Termux par `mpv`
> backend sirf audio chalega. Video ke liye phone ka player ya `mpv-android` use karo.

### mpv-android (optional)

F-Droid se [mpv-android](https://f-droid.org/packages/is.xyz.mpv/) install karo, phir
`--player mpv-android` ya Playing screen par `v`.

### Source se build (fallback)

```sh
pkg update -y && pkg install git rust clang binutils -y
git clone https://github.com/burpyaura/rigi-tui.git
cd rigi-tui
cargo build --release
./target/release/rigi-tui
```

- `clang` zaroori hai (TLS crate ka C code) aur `binutils` linker ke liye
- Pehla build 10-20 min le sakta hai; RAM kam aaye to: `CARGO_BUILD_JOBS=2 cargo build --release`
- Prebuilt binary `aarch64` (2018+ phones) ke liye hai; armv7 ya x86_64 ho to source build karo

## Build

```sh
cargo build --release
```

## Run

```sh
./target/release/rigi-tui
```

### CLI

| Flag | Kya karta hai |
|---|---|
| `--version`, `-V` | Version aur API base print karta hai |
| `--help`, `-h` | Help |
| `--selftest` | Network/login/pagination check — TUI ke bina, exit karta hai |
| `--selftest --json` | Selftest ka output JSON mein (troubleshooting ke liye ideal) |
| `--player <BACKEND>` | `system` \| `mpv-android` \| `x11` \| `mpv` |

### Env vars

| Var | Kya karta hai |
|---|---|
| `RIGI_TUI_PLAYER` | Default player backend (`--player` se kamzor) |
| `RIGI_TUI_NO_PROXY` | Set karo to cookie proxy band — raw URL player ko jayega |
| `RIGI_TUI_DEBUG=1` | Response *shape* (keys + types) `~/.config/rigi-tui/debug.log` mein |

### Screens / keys

| Screen | Keys |
|---|---|
| Login | digits daalo, `Tab` = dialing code ↔ number, `Enter` = OTP bhejo |
| OTP | 6 digit daalo, `Enter` = verify, `r` = resend, `Esc` = back |
| Series | `↑↓/j/k` move, `Enter` = episodes, `n`/`b` = next/prev page, `r` = reload, `p` = phone login, `l` = guest mode, `q` = quit |
| Episodes | `↑↓/j/k` move, `Enter` = play, `n`/`b` = page, `r` = reload, `Esc` = back |
| Playing | `v` = player backend switch, `q` = wapas |

### Troubleshooting

```sh
./rigi-tui --selftest          # environment + login + pagination + episode check
./rigi-tui --selftest --json   # output copy-paste ke liye
```

Selftest batata hai: Android/Termux detect, `mpv`/`am` available hai ya nahi, default player,
guest login, series page 0, pagination (page 0 vs page 1 compare), episodes list, aur ek
episode ka entitlement state.

Crash hone par details `~/.config/rigi-tui/error.log` mein likhi jaati hain aur terminal
wapas normal ho jaata hai.

## Cookie proxy

Kuch episodes ka server-provided encrypted cookie chahiye hota hai. Android players
(ExoPlayer/MovieBox, VLC, mpv-android) custom HTTP headers support **nahi** karte — isliye
app ek chhota local proxy (`127.0.0.1`) chalaati hai:

- Proxy upstream request mein `Cookie` header inject karti hai
- HLS playlists rewrite hoti hain — segment/key URLs bhi proxy ke through jaate hain
- Cookie **sirf process memory** mein rehta hai — argv, logs, `/proc/cmdline` mein nahi
- Proxy sirf wahi URL serve karta hai jo server ne diya, aur wahi cookie jo server ne bheja

`RIGI_TUI_NO_PROXY=1` se proxy bypass ho jaata hai (raw URL player ko jayega — kuch
episodes tabhi chalenge, kyunki unhe cookie chahiye).

## Streaming protocol (APK se reverse-engineered)

- Base: `https://backboard.rigi.club/api/v1`, headers: `x-platform: ANDROID` + app/device headers
- `GET /user/guest` — silent guest login (device headers ke saath) → `jwtToken`
- `POST /auth/sendOtp` — body `{phone, dialingCode, resend, timestamp, hmac}`;
  `hmac = HMAC-SHA256(canonical JSON, embedded key)` (key order matters)
- `POST /auth/verifyOtp` → `{jwtToken}` → `Authorization: Bearer <token>`
- `GET /series/all`, `GET /series/episodes`, `GET /series/episode`
- Episode list ka wrapper `{episode: {...}, series: {...}}` hota hai; `series.freeUpto` se
  free/locked episode decide hota hai (detail ka `isUnlocked` authoritative hai)
- Episode response ka `cookie` field AES-256-CBC (`IV:CIPHERTEXT` hex) encrypted hai —
  decrypt karke player ko pass hota hai (mpv ke liye HTTP header, external player ke liye proxy)
- Video URL nested hota hai: `episode.content.videoUrl`

## Security

- Token `~/.config/rigi-tui/credentials.json` mein **0600** perms ke saath
- Cookie kabhi process argv ya logs mein nahi jaata — mpv IPC socket (0700 temp dir)
  ya in-memory proxy se pass hota hai
- Logs mein sirf redacted/truncated response text; `RIGI_TUI_DEBUG=1` sirf JSON *shape*
  (keys + types, values nahi) `~/.config/rigi-tui/debug.log` mein likhta hai
- Crash log `~/.config/rigi-tui/error.log` mein — cookies nahi, sirf panic details

## Limits / notes

- **Entitlement respect karta hai:** locked episodes UI mein locked dikhte hain aur
  server ne jo access nahi diya wo client khud bypass nahi karta.
- `nonceForPlayIntegrity` TUI mein khali jaata hai (Play Integrity attestation sirf
  Android app ke liye hai) — server agar nonce enforce kare to play reject ho sakta hai.
- API response shapes runtime par verify karna hoga; parser tolerant hai aur mismatch par
  `RIGI_TUI_DEBUG=1` se debug.log mein shape mil jaata hai.
