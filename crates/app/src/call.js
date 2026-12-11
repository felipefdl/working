// Runs inside the Meet page of a call window, before Meet's own code, on every page load.
//
// It strips the page down to the video tiles, joins by itself, keeps the camera away from Meet until the app's
// camera switch is on, clicks Meet's own buttons on behalf of the app's control bar, reports the call state
// back through `window.ipc`, gives Meet the screen the app captures when the user shares one, and opens the
// microphone the way the app's audio settings say.
//
// Meet's class names are generated and change; everything here hooks on what stays put: the `main` element that
// holds the tiles, `jsname` attributes, and (English, forced with `hl=en`) accessibility labels.
(() => {
  if (window.__working) return;

  // WebKit stops a page's animation frames while its window is covered or minimized, and Meet draws what changes
  // inside one, chat messages too: a message would reach the app only when the window shows again, too late for
  // its notification. So while the page is hidden, a frame runs from a timer. Those have negative numbers, to
  // tell them from WebKit's when one is cancelled.
  {
    const frame = window.requestAnimationFrame.bind(window);
    const cancel = window.cancelAnimationFrame.bind(window);
    window.requestAnimationFrame = (callback) =>
      document.hidden ? -setTimeout(() => callback(performance.now()), 16) : frame(callback);
    window.cancelAnimationFrame = (id) => (id < 0 ? clearTimeout(-id) : cancel(id));
  }

  const CSS = `
    html.working-min { background: #131314 !important; }

    /* One line of status text: over the whole page before the call (the lobby is hidden behind it), and in
       the middle of the call area when there is no tile to show. */
    html.working-min.working-lobby body { visibility: hidden !important; }
    #working-status { display: none; }
    html.working-min.working-lobby #working-status,
    html.working-min.working-call.working-empty #working-status {
      display: flex; position: fixed; inset: 0; z-index: 2147483647; visibility: visible;
      align-items: center; justify-content: center; color: #9aa0a6; pointer-events: none;
      font: 500 15px -apple-system, system-ui, sans-serif;
    }
    html.working-min.working-lobby #working-status { background: #131314; }

    /* In the call: the tile area covers the window and lays its tiles out itself. Meet positions each tile
       with inline left/top/width/height computed for its own chrome; those are overridden. Everything else
       Meet puts in that area (the floating self view, pop-ups) and every control it draws on a tile is
       hidden: the app's own bar has the controls, and nothing sits on top of a picture. */
    html.working-min.working-call main {
      inset: 0 !important; z-index: 2147483000 !important; background: #131314 !important;
      display: flex !important; flex-wrap: wrap; align-content: stretch; gap: 6px; padding: 6px;
      box-sizing: border-box;
    }
    html.working-min.working-call main > div[style*="left:"] {
      position: relative !important; left: auto !important; top: auto !important;
      width: auto !important; height: auto !important; flex: 1 1 360px; min-width: 0; min-height: 0;
    }
    html.working-min.working-call main > :not([style*="left:"]) { display: none !important; }
    html.working-min.working-call main button,
    html.working-min.working-call main [role="button"] { display: none !important; }
    html.working-min.working-call [role="dialog"],
    html.working-min.working-call [aria-modal="true"] { display: none !important; }

    /* The tile of the user's own share only says that they are presenting. */
    html.working-min.working-call main > div[data-working="own-share"] { display: none !important; }

    /* Somebody presents: their screen takes the area, the other tiles a narrow column beside it. */
    html.working-min.working-call.working-stage main {
      flex-direction: column; flex-wrap: nowrap; align-items: flex-end; justify-content: flex-start;
    }
    html.working-min.working-call.working-stage main > div[style*="left:"] {
      flex: 0 0 96px; width: 168px !important;
    }
    html.working-min.working-call.working-stage main > div[data-working="stage"] {
      position: absolute !important; left: 6px !important; top: 6px !important; right: 180px; bottom: 6px;
      width: auto !important; height: auto !important;
    }
    html.working-min.working-call.working-stage.working-stage-alone main > div[data-working="stage"] { right: 6px; }
  `;

  // Set once the meeting was handed to the browser, for a page with nothing to join.
  let gaveUp = false;
  // While the stripped view shows, the keyboard is the app's: its control bar has a key for every button. Meet's own
  // shortcuts (Cmd+D, Cmd+E, the space bar that unmutes while held, ...) would act on controls nobody sees, so no
  // key reaches Meet's code or a focused button of its hidden interface. This runs before Meet's code, so these
  // listeners are the window's first. Nothing in the stripped page takes typing: `sendChat` fills the chat field.
  for (const type of ['keydown', 'keypress', 'keyup']) {
    window.addEventListener(
      type,
      (event) => {
        event.stopImmediatePropagation();
        event.preventDefault();
      },
      true,
    );
  }
  let joined = false;
  let joinClickedAt = 0;
  // The camera's master switch, held by the app's camera button. While it is off, a camera request from Meet
  // is answered with a blank picture, so the real camera is never opened.
  let cameraAllowed = false;
  let cameraNudged = 0;
  const cameraTracks = new Set();
  let blankCanvas = null;
  let sent = '';
  let summary = '';
  let tilesSeen = '';
  let micSeen = '';
  let chatSent = '';
  let chatNudged = 0;
  // How loud the microphone is right now, 0 (silent or muted) to 4: the app draws it on its mic button, in
  // place of the self view Meet floats over the call.
  let voice = 0;
  const started = Date.now();

  const label = (el) => (el && el.getAttribute('aria-label')) || '';
  const one = (selector) => document.querySelector(selector);
  const toggle = (jsname, word) =>
    one(`button[data-is-muted][jsname="${jsname}"]`) ||
    [...document.querySelectorAll('button[data-is-muted]')].find((b) => label(b).toLowerCase().includes(word));
  const mic = () => toggle('hw0c9', 'microphone');
  const cam = () => toggle('psRWwc', 'camera');
  const leave = () => one('button[aria-label="Leave call"]');
  const share = () => one('button[jsname="hNGZQc"]') || one('button[aria-label="Share screen"]');
  const hand = () => one('button[jsname="FpSaz"]') || one('button[aria-label^="Raise hand"], button[aria-label^="Lower hand"]');
  // `textContent`, not `innerText`: the lobby is hidden while this runs, and hidden elements have no inner text.
  const byText = (pattern) => [...document.querySelectorAll('button')].find((b) => pattern.test(b.textContent.trim()));
  // A device toggle is on exactly when its label offers to turn it off; a missing device reads as unknown.
  const isOn = (el) => (!el ? '-' : /^turn off/i.test(label(el)) ? '1' : /^turn on/i.test(label(el)) ? '0' : '-');
  // Meet's microphone button reads "Microphone problem" once Meet has lost its microphone and sees none in its
  // place, as when one is unplugged in a call: everyone sees the user as muted. A click on the button then only
  // opens a note, and leaves the button reading "Turn off microphone" with still no microphone, so it is never
  // clicked in that state. Meet looks for a microphone again when the devices change, and only then: it does not
  // notice the one a line opened since, so it is told they changed (`nudgeMic`).
  const micLost = () => /^microphone problem/i.test(label(mic()));
  // The microphone as the app's button shows it: one Meet lost is off.
  const micState = () => (micLost() ? '0' : isOn(mic()));
  let micNudged = 0;
  const nudgeMic = () => {
    micNudged = Date.now();
    if (navigator.mediaDevices) navigator.mediaDevices.dispatchEvent(new Event('devicechange'));
  };
  const click = (el) => el && el.click();
  const stopPresenting = () => byText(/^Stop presenting$/);
  // Meet's chat lives in its side panel, which stays in the page once it has been opened.
  const chatButton = () => one('button[aria-label="Chat with everyone"]');
  const chatPanel = () => one('div[data-panel-id="2"]');
  const chatField = () => one('textarea[aria-label="Send a message"]');
  const setChatField = (field, text) => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(field, text);
    field.dispatchEvent(new Event('input', { bubbles: true }));
  };
  const chatSend = () =>
    one('button[jsname="SoqoBf"]') ||
    [...document.querySelectorAll('button')].find((b) => label(b) === 'Send a message');

  function install() {
    const root = document.documentElement;
    if (!root) return false;
    if (!window.__workingSheet) {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(CSS);
      document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
      window.__workingSheet = sheet;
    }
    if (!document.getElementById('working-status')) {
      const status = document.createElement('div');
      status.id = 'working-status';
      status.textContent = 'Joining…';
      root.appendChild(status);
    }
    return true;
  }

  function tick() {
    if (!install()) return;
    const root = document.documentElement;
    const inCall = !!leave();
    if (inCall) joined = true;
    const phase = inCall ? 'call' : joined ? 'ended' : 'lobby';

    if (phase === 'lobby') {
      const allow = byText(/^Allow microphone and camera$/);
      // Also "Join now without camera", which Meet shows when it has no camera to offer. A button Meet keeps
      // disabled (a guest's, until they give a name) is not a way in.
      const found = byText(/^(Join now|Ask to join|Switch here)/);
      const join = found && !found.disabled && found.getAttribute('aria-disabled') !== 'true' ? found : null;
      if (allow) {
        click(allow);
      } else if (join && Date.now() - joinClickedAt > 2500) {
        // Clicked again while the lobby is still up: an early click can land before Meet is ready for it.
        joinClickedAt = Date.now();
        click(join);
      }
      // Nothing to join automatically (a blocked meeting, an error page): the app moves the meeting to the browser.
      if (!joinClickedAt && !gaveUp && Date.now() - started > 20000) {
        gaveUp = true;
        window.ipc.postMessage('browser');
      }
    }
    // With the switch off, Meet's own camera toggle is kept off too, so nobody sees a black tile. Meet's
    // label lags a click, hence the pause between tries.
    if (!cameraAllowed && isOn(cam()) === '1' && Date.now() - cameraNudged > 1500) {
      cameraNudged = Date.now();
      click(cam());
    }

    // Tiles that are a shared screen: somebody else's goes on stage, the user's own is not shown to them.
    let staged = 0;
    let beside = 0;
    if (phase === 'call') {
      const tiles = [...document.querySelectorAll('main > div[style*="left:"]')];
      for (const tile of tiles) {
        const kind = tileKind(tile);
        if (tile.dataset.working !== kind) tile.dataset.working = kind;
        if (kind === 'stage') staged += 1;
        if (kind === 'person') beside += 1;
      }
      // Each tile's kind and the word that made it a share, never its text: it holds the person's name.
      if (window.__workingTrace) {
        const seen = tiles
          .map((tile) => {
            const word = (tile.textContent.match(/you are presenting|\(your presentation\)|presentation|presenting/i) || [''])[0];
            return `${tile.dataset.working}${word ? ` (${word.toLowerCase()})` : ''}`;
          })
          .join(', ');
        if (seen !== tilesSeen) {
          tilesSeen = seen;
          window.ipc.postMessage('stats|' + JSON.stringify({ tiles: seen }));
        }
      }
    }

    const sharing = !!stopPresenting();
    root.classList.add('working-min');
    root.classList.toggle('working-lobby', phase === 'lobby');
    root.classList.toggle('working-call', phase === 'call');
    root.classList.toggle('working-stage', staged > 0);
    root.classList.toggle('working-stage-alone', staged > 0 && beside === 0);
    root.classList.toggle('working-empty', phase === 'call' && staged + beside === 0);
    const status = document.getElementById('working-status');
    const note = phase === 'lobby' ? 'Joining…' : sharing ? 'You are sharing your screen' : 'Nobody else is here';
    if (status.textContent !== note) status.textContent = note;

    const raised = /^lower hand/i.test(label(hand())) ? '1' : '0';
    const camera = !cam() ? '-' : cameraAllowed && isOn(cam()) === '1' ? '1' : '0';
    const presenting = sharing ? '1' : '0';
    summary = [phase, micState(), camera, raised, presenting].join('|');
    report();
    if (phase === 'call' && micLost() && Date.now() - micNudged > 3000) nudgeMic();
    if (window.__workingTrace) {
      const button = mic();
      const seen = `${label(button)}|${button ? button.dataset.isMuted : ''}`;
      if (seen !== micSeen) {
        micSeen = seen;
        window.ipc.postMessage('stats|' + JSON.stringify({ micButton: seen }));
      }
    }

    // The app's chat panel shows what Meet's own holds, so Meet's is kept open behind the tiles: it is where
    // the messages are, and an open panel is what Meet keeps up to date.
    if (phase === 'call') {
      const button = chatButton();
      if (button && button.getAttribute('aria-expanded') !== 'true' && Date.now() - chatNudged > 1500) {
        chatNudged = Date.now();
        click(button);
      }
      reportChat();
    }
  }

  // What a message says, in parts: plain text, with Meet's line breaks, and links with their address.
  function readParts(node, parts) {
    const add = (text, href) => {
      const last = parts[parts.length - 1];
      if (last && !last.href && !href) last.text += text;
      else if (text) parts.push({ text, href });
    };
    for (const child of node.childNodes) {
      if (child.nodeType === Node.TEXT_NODE) add(child.textContent, '');
      else if (child.nodeType !== Node.ELEMENT_NODE) continue;
      else if (child.tagName === 'BR') add('\n', '');
      else if (child.tagName === 'A' && child.href) add(child.textContent, child.href);
      else readParts(child, parts);
    }
    return parts;
  }

  // One message of the call's chat, as Meet draws it: messages sent in a row share a line with the time, and
  // with the sender's name when it is someone else.
  function readMessage(el) {
    let group = el.parentElement;
    while (group && group.getAttribute('jsname') !== 'xySENc' && !group.querySelector('[jsname="biJjHb"]')) {
      group = group.parentElement;
    }
    const stamp = group && group.querySelector('[jsname="biJjHb"]');
    const time = stamp ? stamp.textContent.trim() : '';
    const head = stamp && stamp.parentElement ? stamp.parentElement.textContent.trim() : '';
    const sender = head.endsWith(time) ? head.slice(0, head.length - time.length).trim() : '';
    return { sender, time, parts: readParts(el.querySelector('[jsname="dTKtvb"]') || el, []) };
  }

  // The chat the app's panel draws from: `chat|` and a JSON object with the messages, oldest first, and whether
  // the meeting lets this person write, which is not known (`null`) until Meet's panel is there.
  function reportChat() {
    const field = chatField();
    const messages = [...document.querySelectorAll('div[data-message-id]')].map(readMessage);
    const writable = chatPanel() ? !!field && !field.disabled : null;
    const chat = JSON.stringify({ messages, writable });
    if (chat !== chatSent) {
      chatSent = chat;
      window.ipc.postMessage('chat|' + chat);
    }
  }

  // The state the app's window draws from: `phase|mic|camera|hand|presenting|voice`.
  function report() {
    const state = `${summary}|${voice}`;
    if (summary && state !== sent) {
      sent = state;
      window.ipc.postMessage(state);
    }
  }

  // What a tile of the call area holds, from its text: the user's own shared screen, someone else's, or a person.
  function tileKind(tile) {
    const text = tile.textContent;
    if (/you are presenting|\(your presentation\)/i.test(text)) return 'own-share';
    return /presentation|presenting/i.test(text) ? 'stage' : 'person';
  }

  // The people in the call, for the pictures in the app's top bar: `people|` and a JSON array with each one's
  // id, name, picture, and whether they are speaking. Meet marks everyone it draws with `data-participant-id`:
  // the others in their tiles, the user in the self view it floats over the call. Someone speaks while the bars
  // of their tile's sound mark (`jsname="QgSmzd"`, the last one in the tile) are animated; for the user it is
  // the microphone's own level.
  //
  // A shared screen has a tile of its own, which is not a person. Meet names it after whoever shares, with
  // "(Presentation)" after the name ("(Your Presentation)" for the user's own), and the user's own also says
  // "You are presenting". Only those tell a share here: the rest of a tile's text (Meet's hidden menus, notes,
  // tooltips) is no sign of one, and a person dropped for it would be missing from the bar for the whole call.
  const PRESENTATION_NAME = /\((your )?presentation\)$/i;
  let peopleSent = '';
  let peopleSeen = '';
  function reportPeople() {
    if (!summary.startsWith('call')) return;
    const people = [];
    const shapes = window.__workingTrace ? [] : null;
    const kinds = new Map();
    for (const el of document.querySelectorAll('main [data-participant-id]')) {
      const tile = el.closest('main > div');
      const me = !tile || !(tile.getAttribute('style') || '').includes('left:');
      if (!me && !kinds.has(tile)) kinds.set(tile, tileKind(tile));
      const kind = me ? 'self' : kinds.get(tile);
      const name = [...el.querySelectorAll('span.notranslate')].map((span) => span.textContent.trim()).find(Boolean) || '';
      const share = kind === 'own-share' || PRESENTATION_NAME.test(name);
      const picture = el.querySelector('img[src*="googleusercontent.com"]');
      if (shapes) shapes.push(`${!tile ? 'loose' : me ? 'floating' : 'tile'} ${kind}${share ? ' share' : ''}${name ? '' : ' unnamed'}${picture ? '' : ' no-picture'}`);
      if (share) continue;
      const mark = [...el.querySelectorAll('[jsname="QgSmzd"]')].pop();
      const speaking = me
        ? voice > 0
        : !!mark && [...mark.children].some((bar) => getComputedStyle(bar).animationName !== 'none');
      people.push({ id: el.dataset.participantId, name, avatar: picture ? picture.src : '', speaking, me });
    }
    // `WORKING_TRACE=1`: where Meet has its people and how each was taken, never a name or a picture: how many
    // are outside the call area, and for each one inside it, its place, its tile's kind, and what it lacks.
    if (shapes) {
      const outside = document.querySelectorAll('[data-participant-id]').length - shapes.length;
      const seen = JSON.stringify({ people: { reported: people.length, outside, found: shapes } });
      if (seen !== peopleSeen) {
        peopleSeen = seen;
        window.ipc.postMessage('stats|' + seen);
      }
    }
    const state = JSON.stringify(people);
    if (state !== peopleSent) {
      peopleSent = state;
      window.ipc.postMessage('people|' + state);
    }
  }

  window.__working = {
    toggleMic: () => (micLost() ? nudgeMic() : click(mic())),
    // The camera's master switch. Turning it on makes Meet ask for the camera again, this time for real.
    setCamera(on) {
      cameraAllowed = on;
      cameraNudged = Date.now();
      if ((isOn(cam()) === '1') !== on) click(cam());
      if (!on) {
        // Meet lets go of the camera when its toggle goes off; this makes sure of it.
        setTimeout(() => {
          cameraTracks.forEach((track) => track.stop());
          cameraTracks.clear();
        }, 500);
      }
      tick();
    },
    // While the user presents, the same button stops it.
    share: () => click(stopPresenting() || share()),
    toggleHand: () => click(hand()),
    // Writes `text` into Meet's chat field and presses its send button, which Meet enables a moment after.
    // Meet empties its field once the message is on its way: the app hears `sent|1` then, and `sent|0` when
    // that did not happen, with Meet's field emptied so that the next try starts clean.
    sendChat(text) {
      const field = chatField();
      if (!field || field.disabled) {
        window.ipc.postMessage('sent|0');
        return;
      }
      setChatField(field, text);
      let tries = 0;
      let pressed = false;
      const follow = () => {
        if (pressed && field.value === '') {
          window.ipc.postMessage('sent|1');
          return;
        }
        if (++tries > 25) {
          if (field.isConnected) setChatField(field, '');
          window.ipc.postMessage('sent|0');
          return;
        }
        const send = chatSend();
        if (!pressed && send && !send.disabled) {
          pressed = true;
          click(send);
        }
        setTimeout(follow, 100);
      };
      follow();
    },
    leave: () => click(leave()),
  };

  // ---- Screen sharing ------------------------------------------------------------------------------------
  // Where the app can (`__workingShare`), it shares the screen itself: Meet's request for a screen opens the
  // macOS picker from the app, which captures what was picked at its real pixels and sends the pictures here.
  // They are drawn on a canvas, and the canvas's stream is what Meet gets as the shared screen. WebKit's own
  // capture is not used: it stops at the display's size in points, which reads blurry on a Retina screen, and
  // its picker stops answering once the app captures the screen too.
  //
  // On a macOS without that picker the request goes to WebKit, lifted as far as it goes. Measured in a call:
  // Meet asks for a screen of at most 1920x1200 at 5 fps, and WebKit answers that with a 640-wide capture;
  // asking for the full size gets the display's size in points.
  //
  // Either way the stream is marked as text-like and its bitrate cap is lifted.

  const SCREEN_BITRATE = 4000000;
  // The tracks that carry the shared screen, by id: the one Meet was given and every copy it makes.
  const screenTracks = new Set();
  const connections = [];
  const boosted = new WeakSet();
  const Devices = window.MediaDevices && MediaDevices.prototype;

  // The app's share: the canvas its pictures are drawn on and the tracks of that canvas's stream.
  let feed = null;
  // Meet's request for a screen, while the picker is open.
  let picking = null;
  // Counts Meet's requests: what the app sends back names the request it answers, so a late picture or end of
  // an earlier share is told apart.
  let request = 0;
  let pictures = 0;

  function adoptScreenTrack(track) {
    if (screenTracks.has(track.id)) return;
    screenTracks.add(track.id);
    // Text and UI: keep detail, drop frames instead.
    track.contentHint = 'detail';
    if (feed) feed.tracks.add(track);
    else track.addEventListener('ended', () => screenTracks.delete(track.id));
  }

  function pickScreen() {
    if (picking) return Promise.reject(new DOMException('A screen is already being picked.', 'InvalidStateError'));
    // A share Meet has let go of, not yet seen as over.
    if (feed) stopFeed();
    return new Promise((resolve, reject) => {
      picking = { resolve, reject };
      request += 1;
      window.ipc.postMessage(`capture|pick|${request}`);
    });
  }

  const sharpSize = () => {
    const scale = window.devicePixelRatio || 2;
    return {
      width: { ideal: Math.round(screen.width * scale) },
      height: { ideal: Math.round(screen.height * scale) },
      frameRate: { ideal: 30 },
    };
  };

  // Patched on the prototype: Meet does not call the method through `navigator.mediaDevices`.
  if (Devices && Devices.getDisplayMedia) {
    const capture = Devices.getDisplayMedia;
    Devices.getDisplayMedia = window.__workingShare
      ? pickScreen
      : async function (constraints = {}) {
          const video = typeof constraints.video === 'object' ? constraints.video : {};
          if (window.__workingTrace) window.ipc.postMessage('stats|' + JSON.stringify({ asked: constraints }));
          let stream;
          try {
            stream = await capture.call(this, { ...constraints, video: { ...video, ...sharpSize() } });
          } catch (error) {
            // The user cancelling the picker is final; anything else gets Meet's own request.
            if (error && error.name === 'NotAllowedError') throw error;
            stream = await capture.call(this, constraints);
          }
          stream.getVideoTracks().forEach(adoptScreenTrack);
          return stream;
        };
  }

  // Meet works with copies of the track it was given; a copy is the screen too.
  if (window.MediaStreamTrack) {
    const clone = MediaStreamTrack.prototype.clone;
    MediaStreamTrack.prototype.clone = function () {
      const copy = clone.call(this);
      if (screenTracks.has(this.id)) adoptScreenTrack(copy);
      const line = micLines.get(this);
      if (line) adoptMicTrack(line, copy);
      return copy;
    };
  }
  if (window.MediaStream) {
    const clone = MediaStream.prototype.clone;
    MediaStream.prototype.clone = function () {
      const copy = clone.call(this);
      if (this.getVideoTracks().some((track) => screenTracks.has(track.id))) {
        copy.getVideoTracks().forEach(adoptScreenTrack);
      }
      const voices = copy.getAudioTracks();
      this.getAudioTracks().forEach((track, index) => {
        const line = micLines.get(track);
        if (line && voices[index]) adoptMicTrack(line, voices[index]);
      });
      return copy;
    };
  }

  function blankCameraTrack() {
    if (!blankCanvas) {
      blankCanvas = document.createElement('canvas');
      blankCanvas.width = 640;
      blankCanvas.height = 360;
      const context = blankCanvas.getContext('2d');
      const paint = () => {
        context.fillStyle = '#000';
        context.fillRect(0, 0, blankCanvas.width, blankCanvas.height);
      };
      paint();
      setInterval(paint, 1000);
    }
    return blankCanvas.captureStream(5).getVideoTracks()[0];
  }

  // ---- Microphone ----------------------------------------------------------------------------------------
  // Which microphone a call uses and how its sound is processed are the app's settings (`audio`, changed in the
  // call window's Audio panel). Meet never holds the microphone's own track: it gets the output of a Web Audio
  // line that the microphone feeds. A change of setting opens the microphone again and feeds the same line, so
  // Meet's track, and its mute, go on as they were.

  // `mic` and `speaker` are a device's name, or null: the microphone Meet asks for, the system's output.
  let audio = {
    mic: null,
    speaker: null,
    echo_cancellation: true,
    noise_suppression: true,
    auto_gain: true,
    ...window.__workingAudio,
  };
  // Counts the changes of the microphone's settings, so a microphone being opened knows whether it got the
  // latest.
  let audioTurn = 0;
  // The id of the chosen speaker, empty for the system's output, and whether the app ever chose one: until
  // then where the page's sound plays is Meet's to say.
  let speakerId = '';
  let routing = false;
  let audioContext = null;
  let audioSent = '';
  // The lines in use, and the line of each track Meet holds.
  const lines = [];
  const micLines = new WeakMap();
  const openMedia = Devices && Devices.getUserMedia;
  // `WKWebView`, whose capture without echo cancellation needs what `docs/workarounds.md` lists; Chromium
  // (WebView2) does not.
  const webkit = !/Chrome\//.test(navigator.userAgent);

  const micConstraints = (base, deviceId) => ({
    ...base,
    ...(deviceId ? { deviceId: { exact: deviceId } } : {}),
    echoCancellation: audio.echo_cancellation,
    noiseSuppression: audio.noise_suppression,
    autoGainControl: audio.auto_gain,
  });

  // Chromium lists the system's default a second time, under ids of their own.
  const devicesOf = async (kind) =>
    (await navigator.mediaDevices.enumerateDevices()).filter(
      (device) => device.kind === kind && device.label && !['default', 'communications'].includes(device.deviceId),
    );
  const microphones = () => devicesOf('audioinput');

  // The call's sound plays where the settings say: on every media element of the page, and on the ones Meet
  // makes later, as they start.
  function routeSound() {
    if (!routing) return;
    for (const element of document.querySelectorAll('audio, video')) {
      if (element.setSinkId && element.sinkId !== speakerId) element.setSinkId(speakerId).catch(() => {});
    }
  }
  if (window.HTMLMediaElement && HTMLMediaElement.prototype.setSinkId) {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = function () {
      if (routing && this.sinkId !== speakerId) this.setSinkId(speakerId).catch(() => {});
      return play.call(this);
    };
  }

  // Opens the microphone of the settings, with the `rest` of what Meet asked for (the camera). A microphone is
  // found by its name, and the page learns the names only once it has had a microphone: before that, the one
  // Meet asks for opens first and the chosen one takes its place.
  async function openMic(base, rest = {}) {
    const open = (more, constraints) => openMedia.call(navigator.mediaDevices, { ...more, audio: constraints });
    const chosen = async () => audio.mic && (await microphones()).find((device) => device.label === audio.mic);
    const known = await chosen();
    // When the chosen one does not open, the call goes on with the one Meet asks for.
    if (known) return open(rest, micConstraints(base, known.deviceId)).catch(() => open(rest, micConstraints(base)));
    const stream = await open(rest, micConstraints(base));
    const first = stream.getAudioTracks()[0];
    if (!audio.mic || !first || first.label === audio.mic) return stream;
    const picked = await chosen();
    // Not plugged in: the call goes on with the one that opened.
    if (!picked) return stream;
    first.stop();
    stream.removeTrack(first);
    try {
      const other = await open({}, micConstraints(base, picked.deviceId)).catch(() => open({}, micConstraints(base)));
      stream.addTrack(other.getAudioTracks()[0]);
    } catch (error) {
      // No microphone after all: the camera that opened with the first one is let go too.
      stream.getTracks().forEach((track) => track.stop());
      throw error;
    }
    return stream;
  }

  async function audioRuns() {
    try {
      if (!audioContext) {
        audioContext = new AudioContext();
        audioContext.addEventListener('statechange', () => {
          if (audioContext.state !== 'running') audioContext.resume().catch(() => {});
        });
      }
      if (audioContext.state !== 'running') {
        await Promise.race([audioContext.resume(), new Promise((done) => setTimeout(done, 500))]);
      }
      return audioContext.state === 'running';
    } catch {
      return false;
    }
  }

  // WebKit evens out how loud the voice is only as part of its echo cancellation: with that off the microphone
  // comes raw, and a laptop's own is then too quiet for Meet to take as speech. So the line rides its own gain
  // there: toward VOICE_TARGET while someone speaks, held in the pauses, with a limiter after it for the peaks.
  const rides = () => webkit && audio.auto_gain && !audio.echo_cancellation;
  const VOICE_TARGET = 0.07;
  const MOST_GAIN = 20;
  // The limiter is a curve with a soft ceiling at full scale, for sound up to LIMIT_SPAN times that. A line's
  // gain node carries the division by the span, so sound well under the ceiling passes as it is.
  const LIMIT_SPAN = 4;
  const limitCurve = new Float32Array(2049).map((_, index) => Math.tanh(LIMIT_SPAN * (index / 1024 - 1)));

  function feedLine(line, real) {
    line.real = real;
    line.rides = rides();
    line.floor = Infinity;
    line.voice = 0;
    // This microphone may be far louder than the last: the gain starts over.
    line.boost = 1;
    line.gain.gain.cancelScheduledValues(0);
    line.gain.gain.value = 1 / LIMIT_SPAN;
    line.source = audioContext.createMediaStreamSource(new MediaStream([real]));
    line.source.connect(line.rides ? line.gain : line.out);
    line.source.connect(line.analyser);
    // Unplugged: the line goes on with a microphone that is left. One that ends as soon as it opens, or comes
    // already ended (and then never says so), is opened again after a pause that doubles up to 8 seconds, not at
    // once and without end: WebKit ends a capture that starts too soon after the last one.
    const fedAt = Date.now();
    const again = () => {
      if (line.real !== real) return;
      line.pause = Date.now() - fedAt < 2000 ? Math.min(8000, (line.pause || 500) * 2) : 0;
      setTimeout(() => line.real === real && refeedLine(line), line.pause);
    };
    real.addEventListener('ended', again);
    if (real.readyState === 'ended') again();
    if (!window.__workingTrace) return;
    for (const step of ['mute', 'unmute', 'ended']) real.addEventListener(step, () => traceMic(step, line));
    traceMic('fed', line);
    for (const wait of [500, 2000, 5000]) setTimeout(() => line.real === real && traceMic(`after ${wait}`, line), wait);
  }

  // How loud the line's microphone is right now, before the gain: the root mean square of its samples.
  function loudness(line) {
    line.analyser.getFloatTimeDomainData(line.samples);
    let sum = 0;
    for (const sample of line.samples) sum += sample * sample;
    return Math.sqrt(sum / line.samples.length);
  }

  function rideGain(line, loud) {
    if (!line.rides || loud === 0) return;
    // The quietest the room gets, creeping up so that it follows a room that got louder.
    line.floor = Math.min(loud, line.floor * 1.02);
    // A pause: the gain holds, so the room's noise is not lifted to a voice's level.
    if (loud < Math.max(line.floor * 3, 0.001)) return;
    // How loud the voice is, moved a step at a time toward what is heard now: a cough or a key press does not
    // pull the gain down, the limiter takes those.
    line.voice = line.voice ? Math.min(Math.max(loud, line.voice * 0.9), line.voice * 1.25) : loud;
    const wanted = Math.min(MOST_GAIN, Math.max(1, VOICE_TARGET / line.voice));
    // Down at once, up slowly.
    line.boost += (wanted - line.boost) * (wanted < line.boost ? 1 : 0.3);
    line.gain.gain.setTargetAtTime(line.boost / LIMIT_SPAN, audioContext.currentTime, 0.05);
  }

  function adoptMicTrack(line, track) {
    line.tracks.add(track);
    micLines.set(track, line);
    // Meet reads which microphone it has from its track.
    Object.defineProperty(track, 'label', { get: () => line.real.label });
    track.getSettings = () => line.real.getSettings();
  }

  // Gives Meet a line's track in place of the microphone's own. Where Web Audio does not run, the stream stays
  // as it is, and a change of setting waits for Meet's next request.
  async function throughLine(stream, base) {
    const real = stream.getAudioTracks()[0];
    if (!real || !(await audioRuns())) return stream;
    const out = audioContext.createMediaStreamDestination();
    const analyser = audioContext.createAnalyser();
    analyser.fftSize = 2048;
    const gain = audioContext.createGain();
    const limiter = audioContext.createWaveShaper();
    limiter.curve = limitCurve;
    limiter.oversample = '4x';
    gain.connect(limiter);
    limiter.connect(out);
    const samples = new Float32Array(analyser.fftSize);
    const line = { base, out, analyser, gain, limiter, samples, tracks: new Set() };
    feedLine(line, real);
    lines.push(line);
    adoptMicTrack(line, out.stream.getAudioTracks()[0]);
    stream.removeTrack(real);
    stream.addTrack(out.stream.getAudioTracks()[0]);
    return stream;
  }

  // Meet stopped every track of the line: the microphone is let go.
  function closeLine(line) {
    line.closed = true;
    lines.splice(lines.indexOf(line), 1);
    line.source.disconnect();
    line.gain.disconnect();
    line.limiter.disconnect();
    line.real.stop();
  }

  // Opens the microphone again for a line: a setting changed, its microphone went away, or the chosen one came
  // back. A line already at it takes a change of setting in the same go, or in one more.
  async function refeedLine(line) {
    if (line.closed || line.busy) return;
    line.busy = true;
    reportAudio();
    let turn;
    do {
      // Let go first: one microphone is not opened two ways at once.
      line.source.disconnect();
      line.real.stop();
      // WebKit takes a moment to wind its echo cancellation down, and a capture without it that starts
      // meanwhile stops giving sound for good.
      if (webkit && !audio.echo_cancellation) await new Promise((done) => setTimeout(done, 2500));
      turn = audioTurn;
      try {
        // Meet may have asked for one microphone by its id, which is gone now: then any will do.
        const stream = await openMic(line.base).catch(() => openMic({ ...line.base, deviceId: undefined }));
        const real = stream.getAudioTracks()[0];
        if (line.closed) real.stop();
        else feedLine(line, real);
      } catch (error) {
        // No microphone to open: the line is silent until one comes or a setting changes.
        traceMic('failed', line, error);
      }
    } while (turn !== audioTurn && !line.closed);
    line.busy = false;
    reportAudio();
  }

  // `WORKING_TRACE=1`: how a line's microphone is doing at `step`, never what it hears.
  function traceMic(step, line, error) {
    if (!window.__workingTrace) return;
    const settings = line.real.getSettings();
    // What a line that rides its gain sends, after the limiter, read from the second trace on.
    if (!line.probe) {
      line.probe = audioContext.createAnalyser();
      line.probe.fftSize = line.analyser.fftSize;
      line.limiter.connect(line.probe);
    }
    const loud = loudness(line);
    line.probe.getFloatTimeDomainData(line.samples);
    const sent = Math.sqrt(line.samples.reduce((sum, sample) => sum + sample * sample, 0) / line.samples.length);
    const report = {
      mic: step, error: error ? `${error.name}: ${error.message}` : undefined, state: line.real.readyState,
      muted: line.real.muted, echo: settings.echoCancellation, rate: settings.sampleRate,
      context: audioContext.state, lines: lines.length, loud, boost: line.rides ? line.boost : 1, sent,
    };
    window.ipc.postMessage('stats|' + JSON.stringify(report));
  }

  // The microphones and speakers there are, the microphone in use, by name, and whether a line is opening its
  // microphone again, for the app's Audio panel: `audio|` and a JSON object. The chosen speaker is found by its
  // name here too.
  async function reportAudio() {
    try {
      const mics = [...new Set((await microphones()).map((device) => device.label))];
      const outputs = window.HTMLMediaElement && HTMLMediaElement.prototype.setSinkId ? await devicesOf('audiooutput') : [];
      const speakers = [...new Set(outputs.map((device) => device.label))];
      const chosen = outputs.find((device) => device.label === audio.speaker);
      speakerId = chosen ? chosen.deviceId : '';
      routing = routing || !!audio.speaker;
      routeSound();
      const line = lines[lines.length - 1];
      const switching = lines.some((other) => other.busy);
      const state = JSON.stringify({ mics, speakers, mic: line ? line.real.label : '', switching });
      if (state !== audioSent) {
        audioSent = state;
        window.ipc.postMessage('audio|' + state);
      }
    } catch {
      // The list could not be read: the panel keeps the last one.
    }
  }

  // The app's audio settings changed: when it is the microphone's, every line opens its microphone again.
  window.__working.setAudio = (next) => {
    const reopen = ['mic', 'echo_cancellation', 'noise_suppression', 'auto_gain'].some((key) => next[key] !== audio[key]);
    audio = next;
    if (reopen) {
      audioTurn += 1;
      [...lines].forEach(refeedLine);
    }
    reportAudio();
  };

  if (window.MediaStreamTrack) {
    const stop = MediaStreamTrack.prototype.stop;
    MediaStreamTrack.prototype.stop = function () {
      stop.call(this);
      const line = micLines.get(this);
      if (line && !line.closed && ![...line.tracks].some((track) => track.readyState === 'live')) closeLine(line);
    };
  }

  setInterval(() => {
    let level = 0;
    for (const line of lines) {
      if (line.real.readyState !== 'live') continue;
      const loud = loudness(line);
      rideGain(line, loud);
      // Speech sits around 0.05 to 0.2 on this scale.
      const sent = loud * (line.rides ? line.boost : 1);
      if (line === lines[lines.length - 1] && isOn(mic()) === '1') level = Math.min(4, Math.floor(sent * 25));
    }
    if (level !== voice) {
      voice = level;
      report();
    }
    reportPeople();
  }, 120);

  if (openMedia) {
    navigator.mediaDevices.addEventListener('devicechange', async () => {
      const names = audio.mic ? (await microphones().catch(() => [])).map((device) => device.label) : [];
      for (const line of [...lines]) {
        // The microphone in use went away, or the chosen one, which the line went on without, is back.
        const back = line.real.label !== audio.mic && names.includes(audio.mic);
        if (line.real.readyState !== 'live' || back) refeedLine(line);
      }
      reportAudio();
    });
    Devices.getUserMedia = async function (constraints = {}) {
      const wanted = { ...constraints };
      const camera = !!wanted.video && cameraAllowed;
      if (!wanted.audio) {
        // The camera switch is off: the picture is blank, and the real camera is never opened.
        if (wanted.video && !camera) return new MediaStream([blankCameraTrack()]);
        const stream = await openMedia.call(this, wanted);
        stream.getVideoTracks().forEach((track) => cameraTracks.add(track));
        return stream;
      }
      const base = typeof wanted.audio === 'object' ? wanted.audio : {};
      const stream = await throughLine(await openMic(base, { ...wanted, video: camera && wanted.video }), base);
      stream.getVideoTracks().forEach((track) => cameraTracks.add(track));
      if (wanted.video && !camera) stream.addTrack(blankCameraTrack());
      reportAudio();
      return stream;
    };
  }

  // The page is up. The app answers with the settings it has now (`setAudio`), which are newer than the ones
  // this script started with when the page loaded again after a change.
  window.ipc.postMessage('ready');

  const sharpen = (parameters) => {
    parameters.degradationPreference = 'maintain-resolution';
    for (const encoding of parameters.encodings || []) {
      // Only the full-size layer; the smaller simulcast layers are for slow receivers.
      if ((encoding.scaleResolutionDownBy || 1) <= 1) {
        encoding.maxBitrate = Math.max(encoding.maxBitrate || 0, SCREEN_BITRATE);
      }
    }
    return parameters;
  };

  if (window.RTCPeerConnection && window.RTCRtpSender) {
    window.RTCPeerConnection = new Proxy(window.RTCPeerConnection, {
      construct(target, args) {
        const connection = new target(...args);
        connections.push(connection);
        return connection;
      },
    });
    // Meet's own settings for the screen stream go through the same lift.
    const setParameters = RTCRtpSender.prototype.setParameters;
    RTCRtpSender.prototype.setParameters = function (parameters, ...rest) {
      const sharing = this.track && screenTracks.has(this.track.id);
      return setParameters.call(this, sharing ? sharpen(parameters) : parameters, ...rest);
    };
  }

  // WebKit's capture is labeled by what it shows ("Screen 1", a window title); a camera has a device name and
  // no display surface.
  const looksLikeScreen = (track) =>
    track.kind === 'video' && (!!track.getSettings().displaySurface || /^(screen|window)\b/i.test(track.label));

  // Meet is done with the share: the app stops capturing.
  function stopFeed() {
    for (const track of feed.tracks) {
      track.stop();
      screenTracks.delete(track.id);
    }
    if (feed.picture) feed.picture.close();
    feed = null;
    window.ipc.postMessage('capture|stop');
  }

  // Redrawn once a second too, so a still screen keeps producing frames for people who join late.
  function paintFeed() {
    if (feed && feed.picture) feed.context.drawImage(feed.picture, 0, 0);
  }

  // Called by the app with each new picture of what is shared, a base64 JPEG. The first one answers Meet's
  // request, so the stream has the picture's size from its start.
  async function frame(id, base64) {
    if (id !== request || (!feed && !picking)) return;
    const turn = ++pictures;
    const binary = atob(base64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
    const picture = await createImageBitmap(new Blob([bytes], { type: 'image/jpeg' }));
    // The share ended meanwhile, or a later picture got here first.
    if (id !== request || (!feed && !picking) || (feed && turn < feed.turn)) {
      picture.close();
      return;
    }
    if (!feed) {
      const canvas = document.createElement('canvas');
      feed = { canvas, context: canvas.getContext('2d'), tracks: new Set(), picture: null, turn: 0, sent: false, idle: 0 };
    }
    // A shared window can be resized while it is shared.
    if (feed.canvas.width !== picture.width || feed.canvas.height !== picture.height) {
      feed.canvas.width = picture.width;
      feed.canvas.height = picture.height;
    }
    const stream = picking && feed.canvas.captureStream(10);
    if (feed.picture) feed.picture.close();
    feed.picture = picture;
    feed.turn = turn;
    paintFeed();
    if (picking) {
      stream.getVideoTracks().forEach(adoptScreenTrack);
      picking.resolve(stream);
      picking = null;
    }
  }
  window.__working.frame = frame;
  // The picker was closed without a choice: to Meet, the user said no.
  window.__working.shareCancelled = (id) => {
    if (id !== request || !picking) return;
    picking.reject(new DOMException('The user did not pick a screen to share.', 'NotAllowedError'));
    picking = null;
  };
  // macOS stopped the capture ("Stop Sharing" in the menu bar, or the shared window closed): Meet hears that
  // its screen ended, as it would from a capture of WebKit's.
  window.__working.shareStopped = (id) => {
    window.__working.shareCancelled(id);
    if (id !== request || !feed) return;
    const tracks = [...feed.tracks].filter((track) => track.readyState === 'live');
    for (const track of feed.tracks) screenTracks.delete(track.id);
    if (feed.picture) feed.picture.close();
    feed = null;
    for (const track of tracks) {
      track.stop();
      track.dispatchEvent(new Event('ended'));
    }
  };

  function boostScreenSenders() {
    const senders = connections
      .filter((connection) => connection.connectionState !== 'closed')
      .flatMap((connection) => connection.getSenders());
    // The share is over once Meet has stopped every track of it, or sends none of them any more.
    if (feed) {
      const carried = senders.some((sender) => feed.tracks.has(sender.track));
      feed.sent = feed.sent || carried;
      feed.idle = carried ? 0 : feed.idle + 1;
      const live = [...feed.tracks].some((track) => track.readyState === 'live');
      if (!live || (feed.sent && feed.idle >= 3)) stopFeed();
    }
    for (const sender of senders) {
      const track = sender.track;
      if (!track) continue;
      // A capture of WebKit's that did not come through the wrapper above: take it over here and ask for
      // full size.
      if (!window.__workingShare && !screenTracks.has(track.id) && looksLikeScreen(track)) {
        adoptScreenTrack(track);
        track.applyConstraints(sharpSize()).catch(() => {});
      }
      if (!screenTracks.has(track.id) || boosted.has(sender)) continue;
      boosted.add(sender);
      sender.setParameters(sender.getParameters()).catch(() => boosted.delete(sender));
    }
  }

  // What the shared screen really is on its way out: capture size, encoder settings, and what the encoder
  // produces. The app prints these lines when started with `WORKING_TRACE=1`.
  const sentBytes = new Map();
  async function reportScreenStats() {
    if (!window.__workingTrace) return;
    let found = false;
    const seen = [];
    for (const connection of connections) {
      if (connection.connectionState === 'closed') continue;
      for (const sender of connection.getSenders()) {
        if (sender.track) {
          const s = sender.track.getSettings();
          seen.push(`${sender.track.kind}:${sender.track.label}:${s.width}x${s.height}`);
        }
        if (!sender.track || !screenTracks.has(sender.track.id)) continue;
        found = true;
        const capture = sender.track.getSettings();
        const encodings = (sender.getParameters().encodings || []).map((e) => ({
          rid: e.rid, active: e.active, max: e.maxBitrate, scale: e.scaleResolutionDownBy,
        }));
        const stats = await sender.getStats();
        const codecs = new Map();
        stats.forEach((s) => s.type === 'codec' && codecs.set(s.id, s.mimeType));
        const layers = [];
        stats.forEach((s) => {
          if (s.type !== 'outbound-rtp') return;
          const before = sentBytes.get(s.id) || s.bytesSent;
          sentBytes.set(s.id, s.bytesSent);
          layers.push({
            rid: s.rid, size: `${s.frameWidth}x${s.frameHeight}`, fps: s.framesPerSecond,
            kbps: Math.round(((s.bytesSent - before) * 8) / 2000), codec: codecs.get(s.codecId),
            limit: s.qualityLimitationReason,
          });
        });
        const limits = sender.track.getCapabilities ? sender.track.getCapabilities() : {};
        const report = {
          capture: `${capture.width}x${capture.height}@${Math.round(capture.frameRate || 0)}`,
          most: `${limits.width && limits.width.max}x${limits.height && limits.height.max}`,
          pixelRatio: window.devicePixelRatio, screen: `${screen.width}x${screen.height}`,
          hint: sender.track.contentHint, degrade: sender.getParameters().degradationPreference, encodings, layers,
        };
        window.ipc.postMessage('stats|' + JSON.stringify(report));
      }
    }
    if (!found) {
      const summary = { screenTracks: screenTracks.size, connections: connections.length, senders: seen };
      window.ipc.postMessage('stats|' + JSON.stringify(summary));
    }
  }

  setInterval(() => {
    tick();
    boostScreenSenders();
    routeSound();
  }, 300);
  setInterval(() => reportScreenStats().catch(() => {}), 2000);
  setInterval(paintFeed, 1000);
})();
