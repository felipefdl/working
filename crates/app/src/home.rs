//! Home: every conversation by recency (or the search results) in a virtualized list, filtered by the chips the
//! Messages header shares and the Unread switch. Beside the conversation list of the Messages and Rail layouts it shows
//! only the message search. Also the rows the lists share.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gchat_core::{GroupId, SearchHit};

use crate::conv_list::{chips, kinds_present, sort_button};
use crate::emoji_font;
use crate::menu;
use crate::search_logic::{Hits, Row, Rows};
use crate::settings::Settings;
use crate::store::{Conv, Store, shows_unread};
use crate::theme::{
  FIELD, FONT_LG, FONT_MD, FONT_SM, FONT_TITLE, MARK, MUTED, RADIUS_SM, RED, ROW_HOVER, ROW_SELECTED, TEXT, rgb,
};
use crate::ui::{Icon, avatar, group_avatar, icon, muted_mark, switch, unread_mark};
use crate::util;

/// Height of a conversation or message row.
pub const ROW_HEIGHT: f32 = 56.0;

/// The window root draws it as a cached view, so it redraws itself whenever what it draws changes: the store, the
/// settings, an image arriving, or the minute its rows' times count.
pub struct HomeView {
  store: Entity<Store>,
  scroll: UniformListScrollHandle,
  /// The search text the list last showed.
  query: String,
  /// Whether every conversation match shows above the message hits.
  all_names: bool,
  _subs: [Subscription; 3],
  _clock: Task<()>,
}

impl HomeView {
  pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
    let tick = store.read(cx).images.tick().clone();
    let subs = [
      cx.observe(&store, |_, _, cx| cx.notify()),
      cx.observe_global::<Settings>(|_, cx| cx.notify()),
      cx.observe(&tick, |_, _, cx| cx.notify()),
    ];
    Self {
      store,
      scroll: UniformListScrollHandle::new(),
      query: String::new(),
      all_names: false,
      _subs: subs,
      _clock: minute_clock(cx),
    }
  }

  fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
    let kept = cx.global::<Settings>().layout.keeps_list();
    let store = self.store.read(cx);
    let convs = conversations(store, kept);
    let rows = home_rows(store, convs.len(), self.all_names);
    let search = store.search.as_ref();
    let mut out = Vec::with_capacity(range.len());
    for ix in range {
      let element = match rows.row(ix) {
        Some(Row::Conversation(at)) => convs
          .get(at)
          .map(|conv| conv_row(&self.store, store, ("home", ix), conv, RowMarks::default(), cx).into_any_element()),
        Some(Row::Hit(at)) => search.and_then(|search| {
          let hit = search.hits.as_ref()?.get(at)?;
          Some(hit_row(&self.store, store, ix, hit, &search.query, cx))
        }),
        Some(Row::MoreNames) => {
          let label = if self.all_names {
            tr!("shell.search.fewer").to_string()
          } else {
            trn!("shell.search.more", rows.held_back())
          };
          Some(
            line_row(label)
              .id("more-names")
              .cursor_pointer()
              .hover(|s| s.bg(rgb(ROW_HOVER)))
              .on_click(cx.listener(|this, _, _, cx| {
                this.all_names = !this.all_names;
                cx.notify();
              }))
              .into_any_element(),
          )
        },
        Some(Row::Status) => {
          let pending = search.is_some_and(|search| search.hits.is_none());
          let text = if pending {
            tr!("shell.search.searching")
          } else {
            tr!("shell.search.no_messages")
          };
          Some(line_row(text).into_any_element())
        },
        None => None,
      };
      let Some(element) = element else {
        break;
      };
      out.push(element);
    }
    out
  }
}

/// The rows of Home's list for `names` conversations and the store's message search.
fn home_rows(store: &Store, names: usize, all_names: bool) -> Rows {
  let hits = store
    .search
    .as_ref()
    .map(|search| search.hits.as_ref().map_or(Hits::Pending, |hits| Hits::Found(hits.len())));
  Rows::new(names, hits, all_names)
}

/// A muted line of Home's list.
fn line_row(text: impl Into<SharedString>) -> Div {
  h_flex()
    .h(px(ROW_HEIGHT))
    .w_full()
    .px_4()
    .items_center()
    .justify_center()
    .text_size(FONT_MD)
    .text_color(rgb(MUTED))
    .child(text.into())
}

/// Redraws a view each minute, for the times its rows show ("4 min").
pub fn minute_clock<V: 'static>(cx: &Context<V>) -> Task<()> {
  cx.spawn(async move |this, cx| {
    loop {
      cx.background_executor().timer(Duration::from_secs(60)).await;
      if this.update(cx, |_, cx| cx.notify()).is_err() {
        break;
      }
    }
  })
}

/// The conversations Home lists. Beside a conversation list (`kept`) they are already there, so Home has none, and a
/// search in one conversation lists only its messages.
fn conversations(store: &Store, kept: bool) -> &[Arc<Conv>] {
  if kept || store.search_scope.is_some() {
    &[]
  } else {
    &store.home
  }
}

/// What the header says: the search under way or done, the conversation the field looks in, or the plain Home.
fn heading(store: &Store) -> String {
  let name = |group: Option<&GroupId>| group.and_then(|group| store.group(group)).map(|conv| conv.g.name.as_str());
  match (&store.search, name(store.search_scope.as_ref())) {
    (Some(search), _) => search_title(&search.query, name(search.group.as_ref()), search.hits.is_some()),
    (None, Some(name)) => tr!("shell.search.in_chat", name = name),
    (None, None) if !store.query.is_empty() => tr!("shell.search.conversations").into(),
    (None, None) => tr!("common.home").into(),
  }
}

/// The title of a message search, under way or `done`: for what, and the conversation it looked in, if only one.
fn search_title(query: &str, place: Option<&str>, done: bool) -> String {
  match (done, place) {
    (true, None) => tr!("shell.search.results", query = query),
    (true, Some(name)) => tr!("shell.search.results_in", query = query, name = name),
    (false, None) => tr!("shell.search.pending", query = query),
    (false, Some(name)) => tr!("shell.search.pending_in", query = query, name = name),
  }
}

/// What Home says when it has no rows.
fn empty_text(store: &Store) -> &'static str {
  if store.search.as_ref().is_some_and(|search| search.hits.is_none()) {
    tr!("shell.search.searching")
  } else if store.search.is_some() {
    tr!("shell.search.no_results")
  } else if store.search_scope.is_some() {
    tr!("shell.search.in_chat_hint")
  } else if !store.query.is_empty() {
    tr!("shell.search.no_conversations")
  } else if store.unread_only {
    tr!("shell.list.no_unread")
  } else {
    tr!("shell.list.none_yet")
  }
}

impl Render for HomeView {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let kept = cx.global::<Settings>().layout.keeps_list();
    let store = self.store.read(cx);
    // Other text is another list: it starts at its top, with the few conversation matches.
    if self.query != store.query {
      self.query.clone_from(&store.query);
      self.all_names = false;
      self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
    }
    // Beside a conversation list the conversation matches are already there: Home is the message search or, with
    // none running, a hint about picking a conversation.
    if kept && store.search.is_none() {
      return select_conversation(!store.query.is_empty()).into_any_element();
    }
    let count = home_rows(store, conversations(store, kept).len(), self.all_names).len();
    let unread_only = store.unread_only;
    // The sort, the Unread switch, and the kind chips pick conversations: a search in one conversation lists none.
    let lists = !kept && store.search_scope.is_none();
    let store_handle = self.store.clone();

    let header = v_flex()
      .flex_shrink_0()
      .child(
        h_flex()
          .h(px(56.))
          .px_4()
          .items_center()
          .justify_between()
          .child(
            div()
              .min_w_0()
              .truncate()
              .text_size(FONT_TITLE)
              .text_color(rgb(TEXT))
              .child(emoji_font::text(heading(store))),
          )
          .when(lists, |header| {
            header.child(h_flex().gap_3().items_center().child(sort_button("sort-home", cx)).child(
              unread_toggle(unread_only).on_click(move |_, _, cx| {
                store_handle.update(cx, |s, cx| s.set_unread_only(!s.unread_only, cx));
              }),
            ))
          }),
      )
      // The filters under the title, while the account has a kind to pick besides All.
      .when(lists && kinds_present(store).next().is_some(), |header| {
        header.child(chips(&self.store, store).w_full().px_4().pb_2())
      });

    let body = if count == 0 {
      div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED))
        .child(empty_text(store))
        .into_any_element()
    } else {
      div()
        .relative()
        .flex_1()
        .min_h_0()
        .child(
          uniform_list(
            "home",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| this.rows(range, cx)),
          )
          .track_scroll(&self.scroll)
          .size_full(),
        )
        .vertical_scrollbar(&self.scroll)
        .into_any_element()
    };

    v_flex().size_full().child(header).child(body).into_any_element()
  }
}

/// The Unread switch of a list header, with its label. The caller sets what a click does.
pub fn unread_toggle(on: bool) -> Stateful<Div> {
  h_flex()
    .id("unread-toggle")
    .gap_2()
    .items_center()
    .cursor_pointer()
    .child(div().text_size(FONT_MD).text_color(rgb(TEXT)).child(tr!("common.unread")))
    .child(switch(on, 18.))
}

/// What the pane beside the conversation list says with nothing open and no search: how to pick a conversation.
/// `typing` adds that Enter searches messages.
fn select_conversation(typing: bool) -> Div {
  let hint = |binding: &str, what: &'static str| {
    let keys = crate::keys::text(binding);
    h_flex()
      .gap_3()
      .items_center()
      .child(
        div().w(px(64.)).flex().justify_end().child(
          div()
            .px_1p5()
            .py_0p5()
            .rounded(RADIUS_SM)
            .bg(rgb(FIELD))
            .text_size(FONT_SM)
            .text_color(rgb(TEXT))
            .child(keys),
        ),
      )
      .child(div().w(px(150.)).text_size(FONT_MD).text_color(rgb(MUTED)).child(what))
  };
  v_flex()
    .size_full()
    .items_center()
    .justify_center()
    .gap_4()
    .child(icon(Icon::Thread, 40., MUTED).opacity(0.5))
    .child(
      div()
        .text_size(FONT_TITLE)
        .text_color(rgb(TEXT))
        .child(tr!("shell.list.select_conversation")),
    )
    .child(
      v_flex()
        .gap_2()
        .when(typing, |hints| hints.child(hint("enter", tr!("shell.search.messages"))))
        .child(hint("secondary-n", tr!("shell.list.new_chat")))
        .child(hint(crate::keys::NEXT_CONVERSATION, tr!("shell.list.next_conversation"))),
    )
}

/// A conversation row's right-click: the conversation's menu at the pointer, as it is when clicked. Every list's
/// conversation rows use it.
pub fn conversation_menu(
  handle: &Entity<Store>,
  id: GroupId,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
  let handle = handle.clone();
  move |event, window, cx| {
    cx.stop_propagation();
    let store = handle.read(cx);
    let Some(conv) = store.group(&id) else {
      return;
    };
    let items = menu::conversation_items(store, &conv.g, event.position, cx);
    menu::show(event.position, items, window, cx);
  }
}

/// How a `conv_row` differs from the row Home draws.
#[derive(Clone, Copy, Default)]
pub struct RowMarks {
  /// The conversation is open: its row is painted selected instead of lighting up under the pointer.
  pub selected: bool,
  /// A pinned conversation shows a pin beside its time.
  pub pin: bool,
  /// The row is stacked for a narrow column: the time ends the name's line and the marks end the preview's, so the
  /// name keeps the width a one-line cluster would take.
  pub stacked: bool,
}

/// One conversation: avatar, name, a preview line led by "You:" or the sender's name (or by "Draft:" with the draft
/// left in it, when it is not the open one), the time of the last message,
/// the muted mark while muted, the pin while pinned (`RowMarks::pin`), and `ui::unread_mark`; name, preview, and time
/// stand out while it shows as unread (`store::shows_unread`). The marks and the time sit on one line at the right, or
/// with `RowMarks::stacked` the time ends the name's line and the marks end the preview's. A click opens it; a
/// right-click shows its menu. The caller sets the id and may restyle the frame.
pub fn conv_row(
  handle: &Entity<Store>,
  store: &Store,
  id: impl Into<ElementId>,
  conv: &Conv,
  marks: RowMarks,
  cx: &App,
) -> Stateful<Div> {
  let g = &conv.g;
  let unread = shows_unread(g);
  let time = g.snippet.as_ref().map_or(g.sort_time, |s| s.time);
  let opened = g.id.clone();
  let right_click = conversation_menu(handle, g.id.clone());
  let handle = handle.clone();
  let name = div()
    .truncate()
    .text_size(FONT_LG)
    .text_color(rgb(TEXT))
    .when(unread, |d| d.font_weight(FontWeight::SEMIBOLD))
    .child(emoji_font::text(conv.name.clone()));
  // A draft left here takes the preview's place, led by "Draft:", as Google Chat shows it. The open conversation shows
  // its last message: its draft is the composer's text, on screen beside it.
  let draft = if store.is_open(&g.id) {
    None
  } else {
    store.drafts.borrow().line(&g.id)
  };
  let preview = match draft {
    Some(line) => h_flex()
      .min_w_0()
      .gap_1()
      .text_size(FONT_MD)
      .child(div().flex_shrink_0().text_color(rgb(RED)).child(tr!("shell.list.draft")))
      .child(div().min_w_0().truncate().text_color(rgb(MUTED)).child(emoji_font::text(line))),
    None => div()
      .truncate()
      .text_size(FONT_MD)
      .text_color(rgb(MUTED))
      .when(unread, |d| d.text_color(rgb(TEXT)))
      .child(emoji_font::text(conv.preview.clone())),
  };
  let time = div()
    .flex_shrink_0()
    .text_size(FONT_SM)
    .text_color(rgb(MUTED))
    .when(unread, |d| d.font_weight(FontWeight::SEMIBOLD).text_color(rgb(TEXT)))
    .child(util::rel_time(time));
  // The muted mark and the pin, ahead of the time (one line) or of the unread mark (stacked).
  let flags = |line: Div| {
    line
      .when(g.muted, |d| d.child(muted_mark()))
      .when(marks.pin && g.pinned, |d| d.child(icon(Icon::Pin, 12., MUTED)))
  };
  let text = v_flex().flex_1().min_w_0().gap_0p5();
  h_flex()
    .id(id)
    .h(px(ROW_HEIGHT))
    .w_full()
    .px_4()
    .gap_3()
    .items_center()
    .cursor_pointer()
    .when(marks.selected, |row| row.bg(rgb(ROW_SELECTED)))
    .when(!marks.selected, |row| row.hover(|s| s.bg(rgb(ROW_HOVER))))
    .on_click(move |_, window, cx| {
      let group = opened.clone();
      handle.update(cx, |s, cx| s.open(group, window, cx));
    })
    .on_mouse_down(MouseButton::Right, right_click)
    .child(group_avatar(&store.images, cx, g, 40.))
    .map(|row| {
      if marks.stacked {
        let first = h_flex().gap_2().items_center().child(name.flex_1().min_w_0()).child(time);
        let second = flags(h_flex().gap_2().items_center().child(preview.flex_1().min_w_0())).child(unread_mark(g));
        row.child(text.child(first).child(second))
      } else {
        let cluster = flags(h_flex().flex_shrink_0().gap_2().items_center())
          .child(time)
          .child(unread_mark(g));
        row.child(text.child(name).child(preview)).child(cluster)
      }
    })
}

/// One message found by the search or listed by a shortcut: sender, conversation, time, and the text with the
/// query's words marked.
pub fn hit_row(handle: &Entity<Store>, store: &Store, ix: usize, hit: &SearchHit, query: &str, cx: &App) -> AnyElement {
  let conversation = store.group(&hit.group).map_or_default(|conv| conv.g.name.clone());
  let title = if conversation.is_empty() || conversation == hit.sender_name {
    hit.sender_name.clone()
  } else {
    format!("{} · {}", hit.sender_name, conversation)
  };
  // One line; newlines become spaces without moving byte offsets.
  let text: String = hit.text.chars().take(400).map(|c| if c == '\n' { ' ' } else { c }).collect();
  let lower = text.to_ascii_lowercase();
  let mark = HighlightStyle {
    background_color: Some(rgb(MARK).into()),
    color: Some(rgb(TEXT).into()),
    ..Default::default()
  };
  let mut marks: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
  for word in query
    .to_ascii_lowercase()
    .split(|c: char| !c.is_alphanumeric())
    .filter(|word| word.len() > 1)
  {
    marks.extend(
      lower
        .match_indices(word)
        .map(|(start, found)| (start..start + found.len(), mark)),
    );
  }
  marks.sort_by_key(|(range, _)| range.start);
  // Overlapping marks would be rejected by the text layout: keep the first of each overlap.
  let mut end = 0;
  marks.retain(|(range, _)| {
    let keep = range.start >= end && text.is_char_boundary(range.start) && text.is_char_boundary(range.end);
    if keep {
      end = range.end;
    }
    keep
  });
  let opened = hit.clone();
  let handle = handle.clone();
  let (marks, fonts) = emoji_font::runs(&text, marks, Vec::new());
  h_flex()
    .id(("hit", ix))
    .h(px(ROW_HEIGHT))
    .w_full()
    .px_4()
    .gap_3()
    .items_center()
    .cursor_pointer()
    .hover(|s| s.bg(rgb(ROW_HOVER)))
    .on_click(move |_, window, cx| handle.update(cx, |store, cx| store.open_hit(&opened, window, cx)))
    .child(avatar(
      &store.images,
      cx,
      hit.sender_avatar.as_deref(),
      None,
      &hit.sender_name,
      40.,
    ))
    .child(
      v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
          div()
            .truncate()
            .text_size(FONT_LG)
            .text_color(rgb(TEXT))
            .child(emoji_font::text(title)),
        )
        .child(
          div()
            .truncate()
            .text_size(FONT_MD)
            .text_color(rgb(MUTED))
            .child(StyledText::new(text).with_highlights(marks).with_font_family_overrides(fonts)),
        ),
    )
    .child(
      div()
        .flex_shrink_0()
        .text_size(FONT_SM)
        .text_color(rgb(MUTED))
        .child(util::rel_time(hit.time)),
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
  use super::search_title;

  #[test]
  fn a_search_title_names_the_one_conversation_it_looked_in() {
    assert_eq!(search_title("lunch", None, true), "Results for \"lunch\"");
    assert_eq!(
      search_title("lunch", Some("Jordan Park"), true),
      "Results for \"lunch\" in Jordan Park"
    );
    assert_eq!(search_title("lunch", None, false), "Searching messages for \"lunch\"…");
    assert_eq!(
      search_title("lunch", Some("Design team"), false),
      "Searching messages for \"lunch\" in Design team…"
    );
  }
}
