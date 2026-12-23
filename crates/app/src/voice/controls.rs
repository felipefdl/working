//! Each visible copy of a recording has its own slider. The conversation and its thread share the same playhead.

use std::time::Duration;

use gchat_core::Attachment;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::{Control, Player, Progress, Speed, State, Voice};
use crate::conv_list::hint;
use crate::theme::{ACCENT, BG, FONT_SM, MUTED, RADIUS_XL, RED, ROW_HOVER, TEXT, Tone, rgb};
use crate::ui::{Icon, icon};
use crate::viewer;

#[derive(IntoElement)]
pub(super) struct Recording {
  pub(super) id: ElementId,
  pub(super) att: Attachment,
  pub(super) bubble: Tone,
}

impl RenderOnce for Recording {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    // Keep the child view, not the conversation list, subscribed to playback ticks.
    window
      .use_keyed_state(self.id.clone(), cx, |window, cx| cx.new(|cx| Controls::new(self, window, cx)))
      .read(cx)
      .clone()
  }
}

struct Controls {
  recording: Recording,
  name: SharedString,
  player: Entity<Player>,
  slider: Entity<SliderState>,
  progress: Progress,
  dragging: bool,
  _subscriptions: [Subscription; 2],
}

impl Controls {
  fn new(recording: Recording, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let name = if recording.att.name.is_empty() {
      tr!("conversation.voice.message").into()
    } else {
      recording.att.name.as_str().into()
    };
    let player = cx.global::<Voice>().0.clone();
    let progress = Self::current(&player, &recording.id, cx).unwrap_or_default();
    let slider = cx.new(|_| SliderState::new().max(1.).step(0.001).default_value(progress.fraction()));
    let subscriptions = [
      cx.observe_in(&player, window, |this: &mut Self, player, window, cx| {
        let current = Self::current(&player, &this.recording.id, cx);
        this.sync(current, window, cx);
      }),
      cx.subscribe(&slider, |this, _, event, cx| this.scrub(event, cx)),
    ];
    Self {
      recording,
      name,
      player,
      slider,
      progress,
      dragging: false,
      _subscriptions: subscriptions,
    }
  }

  fn current(player: &Entity<Player>, id: &ElementId, cx: &App) -> Option<Progress> {
    player
      .read(cx)
      .current
      .as_ref()
      .filter(|session| session.id == *id)
      .map(|session| session.progress)
  }

  fn sync(&mut self, current: Option<Progress>, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(progress) = current {
      self.progress = progress;
    } else if self.progress.state != State::Idle {
      self.progress.state = State::Idle;
      self.progress.position = Duration::ZERO;
    } else {
      return;
    }
    if !self.dragging {
      self
        .slider
        .update(cx, |slider, cx| slider.set_value(self.progress.fraction(), window, cx));
    }
    cx.notify();
  }

  fn scrub(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
    match event {
      SliderEvent::Change(_) => self.dragging = true,
      SliderEvent::Release(value) => {
        self.dragging = false;
        let fraction = value.end();
        self.progress.position = self.progress.duration.mul_f32(fraction);
        self.change(Control::Seek(fraction), cx);
      },
    }
    cx.notify();
  }

  fn change(&self, command: Control, cx: &mut Context<Self>) {
    self
      .player
      .update(cx, |player, cx| player.change(&self.recording.id, self.progress, command, cx));
  }

  fn play_button(&self, cx: &Context<Self>) -> Stateful<Div> {
    let (label, glyph) = match self.progress.state {
      State::Playing => (tr!("conversation.voice.pause"), Icon::Pause),
      State::Loading => (tr!("conversation.voice.cancel_loading"), Icon::X),
      State::Idle => (tr!("conversation.voice.play"), Icon::Play),
      State::Paused => (tr!("conversation.voice.resume"), Icon::Play),
      State::Failed => (tr!("conversation.voice.retry"), Icon::Play),
    };
    button("play", label)
      .size(px(36.))
      .bg(rgb(ACCENT))
      .hover(|s| s.opacity(0.85))
      .child(icon(glyph, 17., BG))
      .on_click(cx.listener(|this, _, _, cx| {
        let recording = &this.recording;
        this.player.update(cx, |player, cx| {
          player.toggle(&recording.id, &recording.att.url, this.progress, cx)
        });
      }))
  }

  fn speed_button(&self, cx: &Context<Self>) -> Stateful<Div> {
    let label = match self.progress.speed {
      Speed::Normal => SharedString::from("1×"),
      Speed::Faster => {
        let mut speed = gchat_core::language::tenths(15);
        speed.push('×');
        SharedString::from(speed)
      },
      Speed::Double => SharedString::from("2×"),
    };
    button("speed", tr!("conversation.voice.speed"))
      .aria_label(tr!("conversation.voice.current_speed", speed = label))
      .w(px(42.))
      .h(px(24.))
      .bg(rgb(BG))
      .hover(|s| s.bg(rgb(ROW_HOVER)))
      .text_color(rgb(TEXT))
      .text_size(FONT_SM)
      .font_weight(FontWeight::SEMIBOLD)
      .child(label)
      .on_click(cx.listener(|this, _, _, cx| {
        this.progress.speed = this.progress.speed.next();
        this.change(Control::Speed(this.progress.speed.rate()), cx);
        cx.notify();
      }))
  }

  fn caption(&self, cx: &App) -> Div {
    let name = self.name.clone();
    let row = h_flex().gap_2().min_w_0().text_size(FONT_SM).text_color(rgb(MUTED));
    let row = match self.progress.state {
      State::Loading => row.child(tr!("common.loading")),
      State::Failed => row.text_color(rgb(RED)).child(tr!("conversation.voice.cannot_play")),
      _ if self.progress.duration.is_zero() => row,
      _ => {
        let elapsed = if self.dragging {
          self.progress.duration.mul_f32(self.slider.read(cx).value().end())
        } else {
          self.progress.position
        };
        let (at, total) = (elapsed.as_secs(), self.progress.duration.as_secs());
        let time = format!("{}:{:02} / {}:{:02}", at / 60, at % 60, total / 60, total % 60);
        row.child(div().flex_shrink_0().child(time))
      },
    };
    row.child(
      div()
        .id("name")
        .min_w_0()
        .truncate()
        .child(name.clone())
        .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx)),
    )
  }
}

impl Render for Controls {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let slider = Slider::new(&self.slider)
      .bg(rgb(ACCENT))
      .text_color(rgb(BG))
      .accessibility_label(tr!("conversation.voice.position"))
      .disabled(self.progress.duration.is_zero());
    h_flex()
      .id("recording")
      .w(px(346.))
      .max_w_full()
      .min_w_0()
      .h(px(58.))
      .gap_2()
      .px_3()
      .rounded(RADIUS_XL)
      .bg(rgb(self.recording.bubble))
      .on_mouse_down(
        MouseButton::Right,
        cx.listener(|this, event: &MouseDownEvent, window, cx| {
          viewer::audio_menu(
            &this.player.read(cx).core.clone(),
            &this.recording.att,
            event.position,
            window,
            cx,
          );
        }),
      )
      .child(self.play_button(cx))
      .child(
        v_flex()
          .flex_1()
          .min_w_0()
          .gap_0p5()
          .child(div().h(px(20.)).px(px(8.)).flex().child(slider))
          .child(self.caption(cx)),
      )
      .child(self.speed_button(cx))
      .child(
        button("save", tr!("conversation.voice.save_as"))
          .size(px(28.))
          .hover(|s| s.bg(rgb(ROW_HOVER)))
          .child(icon(Icon::Download, 16., MUTED))
          .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
            if event.click_count() == 1 {
              viewer::save_attachment(&this.player.read(cx).core.clone(), &this.recording.att, cx);
            }
          })),
      )
  }
}

fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
  h_flex()
    .id(id)
    .role(Role::Button)
    .aria_label(label)
    .tooltip(hint(label))
    .flex_shrink_0()
    .rounded_full()
    .justify_center()
    .cursor_pointer()
}
