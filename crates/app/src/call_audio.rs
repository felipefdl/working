//! The microphone and the speaker of a call, through Apple's voice processing unit.
#![allow(unsafe_code, reason = "AudioToolbox and CoreAudio FFI")]
#![expect(
  clippy::as_conversions,
  clippy::cast_possible_truncation,
  reason = "sizes of the C structs the audio calls take, all small"
)]
//!
//! One audio unit does both ends, which is what lets it take the call's own sound out of the microphone (echo
//! cancellation) and clean the voice up. The unit gives the microphone as 48 kHz mono, which goes to the call in
//! frames of 20 ms, and asks for the speaker's sound, which comes from the frames the call plays.
//!
//! How the voice is cleaned (Standard, Voice Isolation, Wide Spectrum) is macOS's own choice for each app, made
//! in the menu bar while the microphone is on: [`show_mic_modes`] opens it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use gchat_meet::{FRAME, Frame, Level};
use objc2::msg_send;
use objc2::runtime::AnyClass;
use objc2_audio_toolbox::{
  AURenderCallbackStruct, AUVoiceIOOtherAudioDuckingConfiguration, AUVoiceIOOtherAudioDuckingLevel,
  AudioComponentDescription, AudioComponentFindNext, AudioComponentInstanceDispose, AudioComponentInstanceNew,
  AudioOutputUnitStart, AudioOutputUnitStop, AudioUnit, AudioUnitInitialize, AudioUnitRender,
  AudioUnitRenderActionFlags, AudioUnitSetProperty, AudioUnitUninitialize, kAUVoiceIOProperty_BypassVoiceProcessing,
  kAUVoiceIOProperty_OtherAudioDuckingConfiguration, kAUVoiceIOProperty_VoiceProcessingEnableAGC,
  kAudioOutputUnitProperty_CurrentDevice, kAudioOutputUnitProperty_SetInputCallback, kAudioUnitManufacturer_Apple,
  kAudioUnitProperty_SetRenderCallback, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global, kAudioUnitScope_Input,
  kAudioUnitScope_Output, kAudioUnitSubType_VoiceProcessingIO, kAudioUnitType_Output,
};
use objc2_core_audio::{
  AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
  kAudioDevicePropertyStreams, kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
  kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyName,
  kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput,
  kAudioObjectSystemObject,
};
use objc2_core_audio_types::{
  AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, kAudioFormatFlagIsFloat,
  kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFRetained, CFString};

use crate::settings::CallAudio;

/// The unit's bus for the microphone; the speaker's is 0.
const MICROPHONE: u32 = 1;
const SPEAKER: u32 = 0;
/// The speaker starts once this much sound waits (40 ms), so a late frame does not make a gap.
const PRIMED: usize = FRAME * 2;
/// More than this waiting (200 ms) is lag: the oldest goes.
const LATE: usize = FRAME * 10;
/// What is kept after dropping lag (60 ms).
const KEPT: usize = FRAME * 3;

/// The audio devices of this Mac, by the names the system gives them.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Devices {
  pub mics: Vec<String>,
  pub speakers: Vec<String>,
  /// The system's own input, which a call uses unless a microphone is chosen.
  pub default_mic: String,
  /// The system's own output.
  pub default_speaker: String,
}

/// Reads one property of an audio object into `out`, which must be the property's type. `false` when the system
/// refuses.
fn property<T>(object: AudioObjectID, selector: u32, scope: u32, out: &mut T) -> bool {
  let address = AudioObjectPropertyAddress {
    mSelector: selector,
    mScope: scope,
    mElement: kAudioObjectPropertyElementMain,
  };
  let mut size = size_of::<T>() as u32;
  // SAFETY: `out` is a valid `T` and `size` says how many bytes it holds.
  let status = unsafe {
    AudioObjectGetPropertyData(
      object,
      NonNull::from(&address),
      0,
      std::ptr::null(),
      NonNull::from(&mut size),
      NonNull::from(out).cast(),
    )
  };
  status == 0
}

/// How many bytes a property of an audio object holds, 0 when it has none.
fn property_size(object: AudioObjectID, selector: u32, scope: u32) -> usize {
  let address = AudioObjectPropertyAddress {
    mSelector: selector,
    mScope: scope,
    mElement: kAudioObjectPropertyElementMain,
  };
  let mut size = 0u32;
  // SAFETY: valid pointers to an address and a size.
  let status = unsafe {
    AudioObjectGetPropertyDataSize(object, NonNull::from(&address), 0, std::ptr::null(), NonNull::from(&mut size))
  };
  if status == 0 { size as usize } else { 0 }
}

fn name(device: AudioObjectID) -> Option<String> {
  let mut name: *const CFString = std::ptr::null();
  if !property(device, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, &mut name) {
    return None;
  }
  // SAFETY: the property hands over a retained string, or leaves null.
  let name = unsafe { CFRetained::from_raw(NonNull::new(name.cast_mut())?) };
  Some(name.to_string())
}

/// Every audio device with its name and whether it takes sound in and gives sound out.
fn all() -> Vec<(AudioObjectID, String, bool, bool)> {
  let system = kAudioObjectSystemObject as AudioObjectID;
  let count =
    property_size(system, kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal) / size_of::<AudioObjectID>();
  let mut ids = vec![0 as AudioObjectID; count];
  let address = AudioObjectPropertyAddress {
    mSelector: kAudioHardwarePropertyDevices,
    mScope: kAudioObjectPropertyScopeGlobal,
    mElement: kAudioObjectPropertyElementMain,
  };
  let mut size = (count * size_of::<AudioObjectID>()) as u32;
  let Some(out) = NonNull::new(ids.as_mut_ptr()) else {
    return Vec::new();
  };
  // SAFETY: `ids` holds `size` bytes.
  let status = unsafe {
    AudioObjectGetPropertyData(
      system,
      NonNull::from(&address),
      0,
      std::ptr::null(),
      NonNull::from(&mut size),
      out.cast(),
    )
  };
  if status != 0 {
    return Vec::new();
  }
  ids.truncate(size as usize / size_of::<AudioObjectID>());
  ids
    .into_iter()
    .filter_map(|id| {
      let input = property_size(id, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput) > 0;
      let output = property_size(id, kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput) > 0;
      Some((id, name(id)?, input, output))
    })
    .collect()
}

fn default_device(selector: u32) -> Option<AudioObjectID> {
  let mut id: AudioObjectID = 0;
  property(
    kAudioObjectSystemObject as AudioObjectID,
    selector,
    kAudioObjectPropertyScopeGlobal,
    &mut id,
  )
  .then_some(id)
}

/// The device `name` chooses among `all`: a microphone when `input`, else a speaker. `None` when none is chosen
/// or the chosen one is gone, which leaves the system's own.
fn chosen(all: &[(AudioObjectID, String, bool, bool)], name: Option<&str>, input: bool) -> Option<AudioObjectID> {
  let name = name?;
  all
    .iter()
    .find(|device| device.1 == name && if input { device.2 } else { device.3 })
    .map(|device| device.0)
}

/// The microphone and the speaker a call opened now would use, as the system numbers them; 0 where there is none.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Route {
  mic: AudioObjectID,
  speaker: AudioObjectID,
}

/// Where a call with `choice` would hear and play right now: the chosen devices while they are there, else the
/// system's own. It changes when headphones connect or go, when the chosen device is unplugged or back, and when
/// the system's input or output is changed in its menu bar or settings. A unit keeps the devices it was opened
/// with, so a call whose route changed opens its unit again.
pub fn route(choice: &CallAudio) -> Route {
  let all = all();
  let resolve = |name: &Option<String>, input: bool, selector: u32| {
    chosen(&all, name.as_deref(), input)
      .or_else(|| default_device(selector))
      .unwrap_or_default()
  };
  Route {
    mic: resolve(&choice.mic, true, kAudioHardwarePropertyDefaultInputDevice),
    speaker: resolve(&choice.speaker, false, kAudioHardwarePropertyDefaultOutputDevice),
  }
}

/// The microphones and speakers there are now.
pub fn devices() -> Devices {
  let all = all();
  let named = |id: Option<AudioObjectID>| {
    all
      .iter()
      .find(|(device, ..)| Some(*device) == id)
      .map_or_else(String::new, |(_, name, ..)| name.clone())
  };
  Devices {
    mics: all.iter().filter(|device| device.2).map(|device| device.1.clone()).collect(),
    speakers: all.iter().filter(|device| device.3).map(|device| device.1.clone()).collect(),
    default_mic: named(default_device(kAudioHardwarePropertyDefaultInputDevice)),
    default_speaker: named(default_device(kAudioHardwarePropertyDefaultOutputDevice)),
  }
}

/// The microphone's side of the unit: what one callback read, and the samples that do not fill a frame yet.
#[derive(Default)]
struct Capture {
  scratch: Vec<f32>,
  pending: Vec<f32>,
}

/// The speaker's side: the samples waiting to be played.
#[derive(Default)]
struct Playback {
  waiting: VecDeque<f32>,
  primed: bool,
}

/// What the unit's callbacks work with. They run on the unit's own thread.
struct State {
  unit: AudioUnit,
  microphone: flume::Sender<Frame>,
  speaker: flume::Receiver<Frame>,
  capture: Mutex<Capture>,
  playback: Mutex<Playback>,
  /// How loud the newest microphone frame was, as [`Level`] counts it.
  level: AtomicU8,
}

/// The unit has microphone samples: they are read, cut into frames, and sent to the call.
unsafe extern "C-unwind" fn capture(
  context: NonNull<c_void>,
  flags: NonNull<AudioUnitRenderActionFlags>,
  time: NonNull<AudioTimeStamp>,
  _bus: u32,
  frames: u32,
  _data: *mut AudioBufferList,
) -> i32 {
  // SAFETY: the context is the `State` the unit was given, which outlives the running unit.
  let state = unsafe { context.cast::<State>().as_ref() };
  let Ok(mut capture) = state.capture.lock() else {
    return 0;
  };
  let capture = &mut *capture;
  capture.scratch.resize(frames as usize, 0.);
  let mut list = AudioBufferList {
    mNumberBuffers: 1,
    mBuffers: [AudioBuffer {
      mNumberChannels: 1,
      mDataByteSize: frames * size_of::<f32>() as u32,
      mData: capture.scratch.as_mut_ptr().cast(),
    }],
  };
  // SAFETY: the list points at `frames` samples of scratch, and the flags and time are the callback's own.
  let status =
    unsafe { AudioUnitRender(state.unit, flags.as_ptr(), time, MICROPHONE, frames, NonNull::from(&mut list)) };
  if status != 0 {
    return status;
  }
  capture.pending.extend_from_slice(&capture.scratch);
  while capture.pending.len() >= FRAME {
    let frame: Frame = capture.pending.drain(..FRAME).collect();
    state.level.store(Level::of(&frame).0, Ordering::Relaxed);
    // A call that cannot take the frame now loses it: sound never waits.
    let _ = state.microphone.try_send(frame);
  }
  0
}

/// The unit wants sound for the speaker: the call's frames, or silence while none wait.
unsafe extern "C-unwind" fn playback(
  context: NonNull<c_void>,
  flags: NonNull<AudioUnitRenderActionFlags>,
  _time: NonNull<AudioTimeStamp>,
  _bus: u32,
  frames: u32,
  data: *mut AudioBufferList,
) -> i32 {
  // SAFETY: the context is the `State` the unit was given, which outlives the running unit.
  let state = unsafe { context.cast::<State>().as_ref() };
  // SAFETY: the unit hands over a list with one buffer of `frames` mono float samples, as its format says.
  let Some(buffer) = (unsafe { data.as_mut() }).and_then(|list| list.mBuffers.first_mut()) else {
    return 0;
  };
  let wanted = (frames as usize).min(buffer.mDataByteSize as usize / size_of::<f32>());
  if buffer.mData.is_null() {
    return 0;
  }
  // SAFETY: the buffer holds at least `wanted` samples, checked against its size above.
  let out = unsafe { std::slice::from_raw_parts_mut(buffer.mData.cast::<f32>(), wanted) };
  let Ok(mut playback) = state.playback.lock() else {
    out.fill(0.);
    return 0;
  };
  while let Ok(frame) = state.speaker.try_recv() {
    playback.waiting.extend(frame);
  }
  if playback.waiting.len() > LATE {
    let dropped = playback.waiting.len() - KEPT;
    playback.waiting.drain(..dropped);
  }
  if !playback.primed {
    playback.primed = playback.waiting.len() >= PRIMED;
  }
  let got = if playback.primed {
    wanted.min(playback.waiting.len())
  } else {
    0
  };
  for (sample, waiting) in out.iter_mut().zip(playback.waiting.drain(..got)) {
    *sample = waiting;
  }
  if let Some(rest) = out.get_mut(got..) {
    rest.fill(0.);
  }
  if got < wanted {
    playback.primed = false;
  }
  if got == 0 {
    // SAFETY: the flags are the callback's own.
    unsafe { *flags.as_ptr() |= AudioUnitRenderActionFlags::UnitRenderAction_OutputIsSilence };
  }
  0
}

/// Sets one property of the unit from `value`.
fn set<T>(unit: AudioUnit, property: u32, scope: u32, bus: u32, value: &T) -> Result<(), i32> {
  // SAFETY: `value` is a valid `T` of the size passed along.
  let status = unsafe {
    AudioUnitSetProperty(
      unit,
      property,
      scope,
      bus,
      std::ptr::from_ref(value).cast(),
      size_of::<T>() as u32,
    )
  };
  if status == 0 { Ok(()) } else { Err(status) }
}

/// A call's microphone and speaker, running until dropped.
pub struct Audio {
  /// Boxed so that the callbacks' pointer to it stays good.
  state: Box<State>,
}

impl Audio {
  /// Opens the microphone and the speaker `choice` names. The microphone's frames go to `microphone`; what
  /// `speaker` gives is played.
  pub fn start(
    choice: &CallAudio,
    microphone: flume::Sender<Frame>,
    speaker: flume::Receiver<Frame>,
  ) -> Result<Self, String> {
    let description = AudioComponentDescription {
      componentType: kAudioUnitType_Output,
      componentSubType: kAudioUnitSubType_VoiceProcessingIO,
      componentManufacturer: kAudioUnitManufacturer_Apple,
      componentFlags: 0,
      componentFlagsMask: 0,
    };
    // SAFETY: a valid description; null starts the search at the first component.
    let component = unsafe { AudioComponentFindNext(null_mut(), NonNull::from(&description)) };
    if component.is_null() {
      return Err("this Mac has no voice processing unit".into());
    }
    let mut unit: AudioUnit = null_mut();
    // SAFETY: a component found above and a place for the instance.
    let made = unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
    if made != 0 || unit.is_null() {
      return Err(format!("the voice processing unit could not be made ({made})"));
    }
    let audio = Self {
      state: Box::new(State {
        unit,
        microphone,
        speaker,
        capture: Mutex::default(),
        playback: Mutex::default(),
        level: AtomicU8::new(127),
      }),
    };
    // From here `audio` owns the unit: an early return disposes of it.
    audio.configure(choice)?;
    // SAFETY: a configured unit.
    let status = unsafe { AudioUnitInitialize(unit) };
    if status != 0 {
      return Err(format!("voice processing did not start ({status})"));
    }
    // SAFETY: an initialized unit.
    let status = unsafe { AudioOutputUnitStart(unit) };
    if status != 0 {
      return Err(format!("the microphone did not start ({status})"));
    }
    Ok(audio)
  }

  fn configure(&self, choice: &CallAudio) -> Result<(), String> {
    let unit = self.state.unit;
    let all = all();
    let device = |name: &Option<String>, input: bool| chosen(&all, name.as_deref(), input);
    // A device that is gone leaves the system's own in place.
    if let Some(id) = device(&choice.mic, true) {
      set(
        unit,
        kAudioOutputUnitProperty_CurrentDevice,
        kAudioUnitScope_Global,
        MICROPHONE,
        &id,
      )
      .map_err(|status| format!("the microphone could not be chosen ({status})"))?;
    }
    if let Some(id) = device(&choice.speaker, false) {
      set(
        unit,
        kAudioOutputUnitProperty_CurrentDevice,
        kAudioUnitScope_Global,
        SPEAKER,
        &id,
      )
      .map_err(|status| format!("the speaker could not be chosen ({status})"))?;
    }
    let format = AudioStreamBasicDescription {
      mSampleRate: 48_000.,
      mFormatID: kAudioFormatLinearPCM,
      mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
      mBytesPerPacket: 4,
      mFramesPerPacket: 1,
      mBytesPerFrame: 4,
      mChannelsPerFrame: 1,
      mBitsPerChannel: 32,
      mReserved: 0,
    };
    set(
      unit,
      kAudioUnitProperty_StreamFormat,
      kAudioUnitScope_Output,
      MICROPHONE,
      &format,
    )
    .map_err(|status| format!("the microphone's format was refused ({status})"))?;
    set(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, SPEAKER, &format)
      .map_err(|status| format!("the speaker's format was refused ({status})"))?;
    let context = std::ptr::from_ref::<State>(&self.state).cast_mut().cast::<c_void>();
    let capture = AURenderCallbackStruct {
      inputProc: Some(capture),
      inputProcRefCon: context,
    };
    set(
      unit,
      kAudioOutputUnitProperty_SetInputCallback,
      kAudioUnitScope_Global,
      MICROPHONE,
      &capture,
    )
    .map_err(|status| format!("the microphone could not be heard ({status})"))?;
    let playback = AURenderCallbackStruct {
      inputProc: Some(playback),
      inputProcRefCon: context,
    };
    set(
      unit,
      kAudioUnitProperty_SetRenderCallback,
      kAudioUnitScope_Input,
      SPEAKER,
      &playback,
    )
    .map_err(|status| format!("the speaker could not be played ({status})"))?;
    // The switches of the Audio panel. A unit that refuses one keeps its own way.
    let bypass = u32::from(!choice.voice_processing);
    let gain = u32::from(choice.auto_gain);
    for (property, value) in [
      (kAUVoiceIOProperty_BypassVoiceProcessing, bypass),
      (kAUVoiceIOProperty_VoiceProcessingEnableAGC, gain),
    ] {
      if let Err(status) = set(unit, property, kAudioUnitScope_Global, MICROPHONE, &value) {
        tracing::warn!("call audio: a voice processing switch was refused ({status})");
      }
    }
    // The unit turns everything else the Mac plays down while it runs; this is the least it can.
    let ducking = AUVoiceIOOtherAudioDuckingConfiguration {
      mEnableAdvancedDucking: 0,
      mDuckingLevel: AUVoiceIOOtherAudioDuckingLevel::Min,
    };
    if let Err(status) = set(
      unit,
      kAUVoiceIOProperty_OtherAudioDuckingConfiguration,
      kAudioUnitScope_Global,
      SPEAKER,
      &ducking,
    ) {
      tracing::warn!("call audio: other sound stays turned down ({status})");
    }
    Ok(())
  }

  /// How loud the microphone is right now, from 0 (quiet) to 4, for the meter on its button.
  pub fn voice(&self) -> u8 {
    let level = self.state.level.load(Ordering::Relaxed);
    // 50 dB below full scale is where speech starts; every 8 dB above it is a step.
    (60u8.saturating_sub(level) / 8).min(4)
  }

  /// Whether the microphone hears speech right now.
  pub fn speaking(&self) -> bool {
    Level(self.state.level.load(Ordering::Relaxed)).speech()
  }
}

impl Drop for Audio {
  fn drop(&mut self) {
    let unit = self.state.unit;
    // SAFETY: the unit made in `start`. Stopping waits for a running callback, so the state they point at goes
    // only after the last one.
    unsafe {
      AudioOutputUnitStop(unit);
      AudioUnitUninitialize(unit);
      AudioComponentInstanceDispose(unit);
    }
  }
}

/// Opens macOS's own choice of microphone mode (Standard, Voice Isolation, Wide Spectrum), which it offers while
/// the microphone is on.
pub fn show_mic_modes() {
  /// `AVCaptureSystemUserInterfaceMicrophoneModes`.
  const MICROPHONE_MODES: isize = 2;
  let Some(class) = AnyClass::get(c"AVCaptureDevice") else {
    return;
  };
  // SAFETY: a class method taking one NSInteger enum.
  unsafe {
    let _: () = msg_send![class, showSystemUserInterface: MICROPHONE_MODES];
  }
}
