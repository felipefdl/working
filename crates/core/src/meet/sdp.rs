//! The session description a connection is answered with. Meet's servers never send one: its page writes one from
//! the media session's answer, and so does this.

use std::fmt::Write as _;

use super::MediaSession;

/// What Meet sends voices as: Opus, or Opus inside RED with one older frame beside each new one.
const VOICE: &str = "a=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10;useinbandfec=1\r\na=rtcp-fb:111 transport-cc\r\na=rtpmap:63 red/48000/2\r\na=fmtp:63 111/111\r\n";
/// What a picture this client receives may come as: VP8 or VP9.
const PICTURE: &str = "a=rtpmap:104 VP8/90000\r\na=rtcp-fb:104 ccm fir\r\na=rtcp-fb:104 nack\r\na=rtcp-fb:104 nack pli\r\na=rtcp-fb:104 transport-cc\r\na=rtpmap:108 VP9/90000\r\na=fmtp:108 profile-id=0\r\na=rtcp-fb:108 ccm fir\r\na=rtcp-fb:108 nack\r\na=rtcp-fb:108 nack pli\r\na=rtcp-fb:108 transport-cc\r\n";
/// What the screen this client sends goes as: VP8.
const SCREEN: &str = "a=rtpmap:104 VP8/90000\r\na=rtcp-fb:104 ccm fir\r\na=rtcp-fb:104 nack\r\na=rtcp-fb:104 goog-remb\r\na=rtcp-fb:104 transport-cc\r\n";

/// The `a=extmap` lines of a section that name one of `uris`, or all of them when `uris` is empty, under the
/// offer's own numbers.
fn extensions(section: &str, uris: &[&str]) -> String {
  section
    .lines()
    .map(str::trim_end)
    .filter(|line| line.starts_with("a=extmap:") && (uris.is_empty() || uris.iter().any(|uri| line.contains(uri))))
    .fold(String::new(), |mut lines, line| {
      let _ = write!(lines, "{line}\r\n");
      lines
    })
}

fn sends(section: &str) -> bool {
  section
    .lines()
    .any(|line| matches!(line.trim_end(), "a=sendonly" | "a=sendrecv"))
}

/// Meet's side of each section of `offer`, in its order: a section the client sends on is received, a voice it
/// receives comes under the SSRCs 6666 and up that Meet mixes into, and the pictures it receives are `watching`'s:
/// each receiving video section takes the SSRC at its place there, and is inactive without one.
pub(super) fn answer(session: &MediaSession, offer: &str, watching: &[Option<u32>]) -> String {
  let mut pictures = watching.iter().copied();
  let sections: Vec<&str> = offer.split("\r\nm=").skip(1).collect();
  let mids: Vec<&str> = sections
    .iter()
    .map(|section| {
      section
        .lines()
        .find_map(|line| line.trim_end().strip_prefix("a=mid:"))
        .unwrap_or_default()
    })
    .collect();
  let mut sdp = format!(
    "v=0\r\no=- 8126905905702603 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\na=group:BUNDLE {}\r\na=ice-options:trickle\r\na=ice-lite\r\na=msid-semantic:WMS *\r\n",
    mids.join(" ")
  );
  let transport = format!(
    "c=IN IP4 0.0.0.0\r\na=rtcp-mux\r\na=ice-ufrag:{}\r\na=ice-pwd:{}\r\na=fingerprint:sha-256 {}\r\na=setup:passive\r\n",
    session.ufrag, session.pwd, session.fingerprint
  );
  let mut voice = 6666;
  for (index, (section, mid)) in sections.iter().zip(&mids).enumerate() {
    let head = format!("{transport}a=mid:{mid}\r\n");
    if section.starts_with("application") {
      let _ = write!(
        sdp,
        "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\n{head}a=sctp-port:5000\r\na=max-message-size:262144\r\n"
      );
    } else if section.starts_with("video") && sends(section) {
      let _ = write!(
        sdp,
        "m=video 9 UDP/TLS/RTP/SAVPF 104\r\n{head}a=recvonly\r\n{}{SCREEN}",
        extensions(section, &[])
      );
    } else if section.starts_with("video") {
      let kept = extensions(section, &["abs-send-time", "transport-wide-cc"]);
      let _ = write!(sdp, "m=video 9 UDP/TLS/RTP/SAVPF 104 108\r\n{head}");
      let _ = match pictures.next().flatten() {
        Some(ssrc) => write!(
          sdp,
          "a=sendonly\r\n{kept}{PICTURE}a=msid:{ssrc} {ssrc}\r\na=ssrc:{ssrc} cname:{ssrc}\r\na=ssrc:{ssrc} msid:{ssrc} {ssrc}\r\n"
        ),
        None => write!(sdp, "a=inactive\r\n{kept}{PICTURE}"),
      };
    } else if sends(section) {
      let _ = write!(
        sdp,
        "m=audio 9 UDP/TLS/RTP/SAVPF 111 63\r\n{head}a=recvonly\r\n{}{VOICE}",
        extensions(section, &[])
      );
    } else {
      let kept = extensions(section, &["ssrc-audio-level", "abs-send-time", "transport-wide-cc"]);
      let _ = write!(
        sdp,
        "m=audio 9 UDP/TLS/RTP/SAVPF 111 63\r\n{head}a=sendonly\r\n{kept}{VOICE}a=msid:{voice} {voice}\r\na=ssrc:{voice} cname:{voice}\r\na=ssrc:{voice} msid:{voice} {voice}\r\n"
      );
      voice += 1;
    }
    if index == 0 {
      for (address, port, priority) in &session.candidates {
        let _ = write!(
          sdp,
          "a=candidate:{priority} 1 udp {priority} {address} {port} typ host generation 0\r\n"
        );
      }
      sdp.push_str("a=end-of-candidates\r\n");
    }
  }
  sdp
}

#[cfg(test)]
mod tests {
  use super::super::MediaSession;
  use super::answer;

  fn session() -> MediaSession {
    MediaSession {
      id: "xyz".into(),
      fingerprint: "AB:CD".into(),
      ufrag: "ufrag".into(),
      pwd: "pwd".into(),
      candidates: vec![("192.0.2.7".into(), 19305, 100)],
      channels: Vec::new(),
    }
  }

  const OFFER: &str = "v=0\r\ns=-\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\na=extmap:3 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\na=extmap:1 urn:ietf:params:rtp-hdrext:sdes:mid\r\na=sendonly\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:1\r\na=extmap:3 urn:ietf:params:rtp-hdrext:ssrc-audio-level\r\na=extmap:1 urn:ietf:params:rtp-hdrext:sdes:mid\r\na=recvonly\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:2\r\na=recvonly\r\nm=video 9 UDP/TLS/RTP/SAVPF 104\r\na=mid:3\r\na=recvonly\r\nm=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\na=mid:4\r\n";

  #[test]
  fn each_section_gets_meets_side() {
    let sdp = answer(&session(), OFFER, &[]);
    assert!(sdp.contains("a=group:BUNDLE 0 1 2 3 4\r\n"));
    let sections: Vec<&str> = sdp.split("\r\nm=").skip(1).collect();
    assert_eq!(sections.len(), 5);
    let section = |index: usize| sections.get(index).copied().unwrap_or_default();
    // The voice the client sends is received, with every extension it offered.
    assert!(section(0).contains("a=recvonly") && section(0).contains("sdes:mid"));
    assert!(section(0).contains("a=candidate:100 1 udp 100 192.0.2.7 19305 typ host"));
    // The voices it receives come under 6666 and up, without the extension Meet does not send.
    assert!(
      section(1).contains("a=sendonly") && section(1).contains("a=ssrc:6666 ") && !section(1).contains("sdes:mid")
    );
    assert!(section(2).contains("a=ssrc:6667 ") && !section(2).contains("a=candidate"));
    assert!(section(3).starts_with("video") && section(3).contains("a=inactive"));
    assert!(section(4).starts_with("application") && section(4).contains("a=setup:passive"));
  }

  #[test]
  fn a_watched_picture_comes_under_its_own_ssrc() {
    let sdp = answer(&session(), OFFER, &[Some(1_755_113_953)]);
    assert!(sdp.contains("a=sendonly\r\na=rtpmap:104 VP8/90000"));
    assert!(sdp.contains("a=ssrc:1755113953 cname:1755113953\r\n"));
    assert!(!sdp.contains("a=inactive"));
    // Each receiving video section takes the SSRC at its place; one without is inactive.
    let two = OFFER.replace(
      "m=application",
      "m=video 9 UDP/TLS/RTP/SAVPF 104\r\na=mid:5\r\na=recvonly\r\nm=application",
    );
    let sdp = answer(&session(), &two, &[None, Some(77)]);
    let sections: Vec<&str> = sdp.split("m=").collect();
    assert!(sections[4].starts_with("video") && sections[4].contains("a=inactive"));
    assert!(sections[5].starts_with("video") && sections[5].contains("a=ssrc:77 cname:77"));
  }
}
