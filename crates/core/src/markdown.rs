//! Markdown, as an agent writes an email, made into HTML that mail clients draw the way Gmail's compose writes it.
//!
//! Mail clients ignore stylesheets and draw `<p>` and headings with margins of their own, so every block is a
//! `<div>` (or a list, quote, table, or rule with its style inline), blocks are apart by an empty
//! `<div><br></div>` as Gmail's compose puts a blank line, and inline formatting is Gmail's own tags (`<b>`, `<i>`,
//! `<strike>`).

use pulldown_cmark::{Alignment, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};

use crate::mail::escape_html;
use crate::markup::link_address;

/// What Gmail's compose writes for a blank line, which sets blocks apart.
const SPACER: &str = "<div><br></div>";
const CODE: &str = "<code style=\"font-family:monospace\">";
const CODE_BLOCK: &str = "<pre style=\"font-family:monospace;white-space:pre-wrap;margin:0\">";
/// Gmail's own quote style.
const QUOTE: &str = "<blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">";
const TABLE: &str = "<table style=\"border-collapse:collapse\">";
const CELL: &str = "border:1px solid #ccc;padding:4px 8px";
/// A list's own top and bottom margins go: the spacer around it already sets it apart.
const LIST_STYLE: &str = " style=\"margin-top:0;margin-bottom:0\">";

/// `markdown` (`CommonMark` with tables and strikethrough) as email HTML. Text is escaped; HTML written in the Markdown
/// passes through, as Markdown defines; a line break inside a paragraph stays a line break (`<br>`); links go only to
/// `http`, `https`, `mailto`, and `tel` addresses (any other keeps its label as text), and images only from `http`
/// and `https`, or from a file on this computer (a `file://` address or an absolute path, which the send uploads as
/// an inline image: `mail::local_image_path`); any other shows its description. Blank lines at the start and the end
/// write nothing.
pub(crate) fn email_html(markdown: &str) -> String {
  let mut writer = Writer {
    out: String::new(),
    blocks: vec![false],
    columns: Vec::new(),
    cell: 0,
    head: false,
    body_open: false,
    code: None,
    links: Vec::new(),
    image: None,
  };
  for event in Parser::new_ext(markdown, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
    writer.event(event);
  }
  writer.out
}

/// An image being read: where it comes from (when it may be shown), its description so far, and how many images are
/// open inside its description.
struct Image {
  src: Option<String>,
  alt: String,
  depth: usize,
}

struct Writer {
  out: String,
  /// Per open container (the email, a quote, a list item): whether a block was written in it yet, so the next one
  /// gets a spacer before it.
  blocks: Vec<bool>,
  /// The open table's column alignments, and the cell of its row being written.
  columns: Vec<Alignment>,
  cell: usize,
  /// Writing the table's head row.
  head: bool,
  /// The open table's `<tbody>` was written.
  body_open: bool,
  /// The open code block's text so far.
  code: Option<String>,
  /// Per open link: whether it was written as `<a>` (false when its label stays text).
  links: Vec<bool>,
  image: Option<Image>,
}

impl Writer {
  fn event(&mut self, event: Event<'_>) {
    if let Some(image) = &mut self.image {
      match event {
        Event::Start(Tag::Image { .. }) => image.depth += 1,
        Event::End(TagEnd::Image) if image.depth > 0 => image.depth -= 1,
        Event::End(TagEnd::Image) => self.finish_image(),
        Event::Text(text) | Event::Code(text) => image.alt.push_str(&text),
        _ => {},
      }
      return;
    }
    if let Some(code) = &mut self.code {
      match event {
        Event::Text(text) => code.push_str(&text),
        Event::End(TagEnd::CodeBlock) => self.finish_code(),
        _ => {},
      }
      return;
    }
    match event {
      Event::Start(tag) => self.start(tag),
      Event::End(tag) => self.end(tag),
      Event::Text(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
        self.out.push_str(&escape_html(&text));
      },
      Event::Code(text) => {
        self.out.push_str(CODE);
        self.out.push_str(&escape_html(&text));
        self.out.push_str("</code>");
      },
      Event::Html(html) | Event::InlineHtml(html) => self.out.push_str(&html),
      Event::FootnoteReference(name) => self.out.push_str(&escape_html(&format!("[^{name}]"))),
      Event::SoftBreak | Event::HardBreak => self.out.push_str("<br>"),
      Event::Rule => {
        self.block();
        self.out.push_str("<hr>");
      },
      Event::TaskListMarker(done) => self.out.push_str(if done { "[x] " } else { "[ ] " }),
    }
  }

  /// A block starts in the open container: a spacer goes before it when it is not the container's first.
  fn block(&mut self) {
    if let Some(written) = self.blocks.last_mut() {
      if *written {
        self.out.push_str(SPACER);
      }
      *written = true;
    }
  }

  fn start(&mut self, tag: Tag<'_>) {
    match tag {
      Tag::Paragraph | Tag::FootnoteDefinition(_) | Tag::DefinitionList | Tag::MetadataBlock(_) => {
        self.block();
        self.out.push_str("<div>");
      },
      Tag::DefinitionListTitle | Tag::DefinitionListDefinition => self.out.push_str("<div>"),
      Tag::Heading { level, .. } => {
        self.block();
        let size = match level {
          HeadingLevel::H1 => "150%",
          HeadingLevel::H2 => "130%",
          HeadingLevel::H3 => "115%",
          HeadingLevel::H4 | HeadingLevel::H5 | HeadingLevel::H6 => "100%",
        };
        self.out.extend(["<div style=\"font-size:", size, "\"><b>"]);
      },
      Tag::BlockQuote(_) => {
        self.block();
        self.out.push_str(QUOTE);
        self.blocks.push(false);
      },
      Tag::CodeBlock(_) => {
        self.block();
        self.code = Some(String::new());
      },
      Tag::HtmlBlock => self.block(),
      Tag::List(Some(start)) => {
        self.block();
        if start == 1 {
          self.out.extend(["<ol", LIST_STYLE]);
        } else {
          self.out.extend(["<ol start=\"", &start.to_string(), "\"", LIST_STYLE]);
        }
      },
      Tag::List(None) => {
        self.block();
        self.out.extend(["<ul", LIST_STYLE]);
      },
      Tag::Item => {
        self.out.push_str("<li>");
        self.blocks.push(false);
      },
      Tag::Table(columns) => {
        self.block();
        self.columns = columns;
        self.body_open = false;
        self.out.push_str(TABLE);
      },
      Tag::TableHead => {
        self.head = true;
        self.cell = 0;
        self.out.push_str("<thead><tr>");
      },
      Tag::TableRow => {
        if !self.body_open {
          self.body_open = true;
          self.out.push_str("<tbody>");
        }
        self.cell = 0;
        self.out.push_str("<tr>");
      },
      Tag::TableCell => {
        let align = match self.columns.get(self.cell) {
          Some(Alignment::Center) => "center",
          Some(Alignment::Right) => "right",
          Some(Alignment::Left | Alignment::None) | None => "left",
        };
        let name = if self.head { "th" } else { "td" };
        self.out.extend(["<", name, " style=\"", CELL, ";text-align:", align, "\">"]);
      },
      Tag::Emphasis => self.out.push_str("<i>"),
      Tag::Strong => self.out.push_str("<b>"),
      Tag::Strikethrough => self.out.push_str("<strike>"),
      Tag::Superscript => self.out.push_str("<sup>"),
      Tag::Subscript => self.out.push_str("<sub>"),
      Tag::Link { link_type, dest_url, .. } => {
        let dest = if matches!(link_type, LinkType::Email) {
          format!("mailto:{dest_url}")
        } else {
          dest_url.to_string()
        };
        let href = named_address(&dest);
        if let Some(href) = &href {
          self.out.extend(["<a href=\"", &escape_html(href), "\">"]);
        }
        self.links.push(href.is_some());
      },
      Tag::Image { dest_url, .. } => {
        let web = named_address(&dest_url).filter(|src| {
          src
            .split_once(':')
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        });
        let src = web.or_else(|| crate::mail::local_image_path(&dest_url).map(|_| dest_url.trim().to_string()));
        self.image = Some(Image { src, alt: String::new(), depth: 0 });
      },
    }
  }

  fn end(&mut self, tag: TagEnd) {
    match tag {
      TagEnd::Paragraph
      | TagEnd::FootnoteDefinition
      | TagEnd::DefinitionList
      | TagEnd::DefinitionListTitle
      | TagEnd::DefinitionListDefinition
      | TagEnd::MetadataBlock(_) => self.out.push_str("</div>"),
      TagEnd::Heading(_) => self.out.push_str("</b></div>"),
      TagEnd::BlockQuote(_) => {
        self.blocks.pop();
        self.out.push_str("</blockquote>");
      },
      TagEnd::HtmlBlock => {
        let kept = self.out.trim_end_matches('\n').len();
        self.out.truncate(kept);
      },
      TagEnd::List(true) => self.out.push_str("</ol>"),
      TagEnd::List(false) => self.out.push_str("</ul>"),
      TagEnd::Item => {
        self.blocks.pop();
        self.out.push_str("</li>");
      },
      TagEnd::Table => {
        if self.body_open {
          self.out.push_str("</tbody>");
        }
        self.out.push_str("</table>");
      },
      TagEnd::TableHead => {
        self.head = false;
        self.out.push_str("</tr></thead>");
      },
      TagEnd::TableRow => self.out.push_str("</tr>"),
      TagEnd::TableCell => {
        self.out.push_str(if self.head { "</th>" } else { "</td>" });
        self.cell += 1;
      },
      TagEnd::Emphasis => self.out.push_str("</i>"),
      TagEnd::Strong => self.out.push_str("</b>"),
      TagEnd::Strikethrough => self.out.push_str("</strike>"),
      TagEnd::Superscript => self.out.push_str("</sup>"),
      TagEnd::Subscript => self.out.push_str("</sub>"),
      TagEnd::Link => {
        if self.links.pop() == Some(true) {
          self.out.push_str("</a>");
        }
      },
      // Their ends are read in `event` while the block or image is open.
      TagEnd::CodeBlock | TagEnd::Image => {},
    }
  }

  /// The code block's text, its last line break dropped, kept as written.
  fn finish_code(&mut self) {
    if let Some(code) = self.code.take() {
      self.out.push_str(CODE_BLOCK);
      self.out.push_str(&escape_html(code.trim_end_matches('\n')));
      self.out.push_str("</pre>");
    }
  }

  /// The image, or its description as text when it may not be shown.
  fn finish_image(&mut self) {
    if let Some(image) = self.image.take() {
      let alt = escape_html(&image.alt);
      match image.src {
        Some(src) => self.out.extend(["<img src=\"", &escape_html(&src), "\" alt=\"", &alt, "\">"]),
        None => self.out.push_str(&alt),
      }
    }
  }
}

/// `dest` when it names an address a link may go to (`http`, `https`, `mailto`, `tel`): `markup::link_address`
/// without the `https://` it adds where no scheme is named, which in an email has no page to be relative to.
fn named_address(dest: &str) -> Option<String> {
  link_address(dest).filter(|address| address == dest.trim())
}

#[cfg(test)]
mod tests {
  use super::email_html;

  #[test]
  fn paragraphs_are_divs_apart_by_a_blank_line_and_keep_their_line_breaks() {
    assert_eq!(
      email_html("\n\nHi Jordan,\nnoon works.\n\nSee you <there> & then.\n\n"),
      "<div>Hi Jordan,<br>noon works.</div><div><br></div><div>See you <there> &amp; then.</div>",
    );
    assert_eq!(
      email_html("1 < 2 > 0 & \"x\""),
      "<div>1 &lt; 2 &gt; 0 &amp; &quot;x&quot;</div>"
    );
    assert_eq!(email_html("  \n\n "), "");
  }

  #[test]
  fn inline_formatting_uses_gmails_tags() {
    assert_eq!(
      email_html("**bold** *italic* ~~gone~~ `a<b`"),
      "<div><b>bold</b> <i>italic</i> <strike>gone</strike> <code style=\"font-family:monospace\">a&lt;b</code></div>",
    );
  }

  #[test]
  fn links_go_only_to_named_web_mail_and_phone_addresses() {
    assert_eq!(
      email_html(
        "[docs](https://example.com/a?b=1&c=\"2\") [x](javascript:alert(1)) [y](/relative) <jpark@example.com>"
      ),
      "<div><a href=\"https://example.com/a?b=1&amp;c=&quot;2&quot;\">docs</a> x y \
       <a href=\"mailto:jpark@example.com\">jpark@example.com</a></div>",
    );
    assert_eq!(
      email_html("![chart](https://example.com/c.png) ![web](//c.png) ![x](javascript:alert(1))"),
      "<div><img src=\"https://example.com/c.png\" alt=\"chart\"> web x</div>",
    );
    // A file on this computer, by address or by path, stays an image: the send uploads it as an inline image.
    let path = std::env::temp_dir().join("c.png");
    let url = reqwest::Url::from_file_path(&path).expect("absolute");
    assert_eq!(
      email_html(&format!("![by address](<{url}>) ![by path](<{}>)", path.display())),
      format!(
        "<div><img src=\"{url}\" alt=\"by address\"> <img src=\"{}\" alt=\"by path\"></div>",
        path.display()
      ),
    );
  }

  #[test]
  fn lists_nest_without_spacers_inside_them() {
    assert_eq!(
      email_html("Agenda:\n\n- one\n- two\n  1. a\n  2. b\n\n3. three"),
      "<div>Agenda:</div><div><br></div>\
       <ul style=\"margin-top:0;margin-bottom:0\"><li>one</li><li>two\
       <ol style=\"margin-top:0;margin-bottom:0\"><li>a</li><li>b</li></ol></li></ul><div><br></div>\
       <ol start=\"3\" style=\"margin-top:0;margin-bottom:0\"><li>three</li></ol>",
    );
  }

  #[test]
  fn headings_code_quotes_and_rules_carry_their_style_inline() {
    assert_eq!(
      email_html("# Plan\n\n```\nfn a() {\n    b < c\n}\n```\n\n> Quoted\n>\n> twice\n\n---"),
      "<div style=\"font-size:150%\"><b>Plan</b></div><div><br></div>\
       <pre style=\"font-family:monospace;white-space:pre-wrap;margin:0\">fn a() {\n    b &lt; c\n}</pre><div><br></div>\
       <blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">\
       <div>Quoted</div><div><br></div><div>twice</div></blockquote><div><br></div><hr>",
    );
  }

  #[test]
  fn tables_keep_their_column_alignment() {
    let cell = |name: &str, align: &str, text: &str| {
      format!("<{name} style=\"border:1px solid #ccc;padding:4px 8px;text-align:{align}\">{text}</{name}>")
    };
    assert_eq!(
      email_html("| Item | Qty | Note |\n|:-----|----:|:----:|\n| Tea | 2 | <b>hot</b> |"),
      format!(
        "<table style=\"border-collapse:collapse\"><thead><tr>{}{}{}</tr></thead><tbody><tr>{}{}{}</tr></tbody></table>",
        cell("th", "left", "Item"),
        cell("th", "right", "Qty"),
        cell("th", "center", "Note"),
        cell("td", "left", "Tea"),
        cell("td", "right", "2"),
        cell("td", "center", "<b>hot</b>"),
      ),
    );
  }

  #[test]
  fn html_blocks_pass_through() {
    assert_eq!(
      email_html("<table><tr><td>x</td></tr></table>\n\nAfter"),
      "<table><tr><td>x</td></tr></table><div><br></div><div>After</div>",
    );
  }
}
