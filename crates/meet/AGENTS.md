# crates/meet

`gchat-meet`: the media side of a Google Meet call without Meet's page. WebRTC, Opus, and VP8/VP9 live here; the calls Meet's page makes and the frames of its data channels are `gchat_core::meet`. No GPUI types, no devices: the caller feeds the microphone and the screen in and plays and draws what comes out.

## Conventions

- macOS only for now: the crate is empty elsewhere (`#![cfg(target_os = "macos")]` and target-specific dependencies), where meetings open in the browser.
- `Call::join` runs a call on its own Tokio runtime and thread. Sound is 48 kHz mono in 20 ms frames (`FRAME` samples); a decoded picture is BGRA (`Picture`); a screen to send is I420 (`Screen`). Sound and pictures go through bounded channels and are dropped when their reader is late: a call never waits for its window.
- A person is one device on one connection (`call::Link`); a shared screen is a second device of the same person on a second connection, with a token of its own (`Room::second`). A link's sections are added in the page's order, because Meet tells a stream by its section: the voice it sends, the screen for a share, three voices to receive, and for a person `PICTURES` pictures to receive.
- Meet's servers never send a session description: `MediaSession::answer` writes it. A watched picture comes under its sender's own SSRC, so watching one renegotiates the connection with that SSRC in the answer (`call::watch`). The call watches up to `PICTURES` at once: other people's shared screens, the newest first, then their cameras. Each has a receiving video section of its own, which it keeps while it is watched (`Shared::slots`): moving a picture to another section makes its stream start over. A `Picture` carries the device that sends it.
- Meet mixes voices into three streams (SSRC 6666 and up) and names the speakers in each packet's contributing sources, with the loudness extension: that is who speaks (`call::hear`).
- `voice::Player` is the jitter buffer: a stream starts once it holds 60 ms, a missing packet is rebuilt from the next one's error correction or guessed by the decoder, and a stream a quarter second behind skips ahead. Its counts tell what it did.
- `picture::Assembler` puts a stream's packets back into frames; after a lost frame nothing is shown until a whole picture comes, which `call::view` asks for once a second.
- libvpx is linked into the binary (`VPX_STATIC=1` in `.cargo/config.toml`). Local builds and the gate take Homebrew's (`brew install libvpx`); release builds make their own for each target and macOS 13 (`scripts/libvpx.sh`), since Homebrew's is the build machine's architecture and macOS only. libopus is built from source by the `opus` crate.
- `Call::demo` (`demo.rs`) is the made-up call of `WORKING_DEMO=1`: invented people who speak in turn, write in the chat, and share a drawn screen, with no network and no sound. It answers every order a real call takes; a new order needs a demo answer too.
- `examples/call.rs` joins a meeting for real with the saved session and prints counts and shapes: never names, message text, or tokens.
