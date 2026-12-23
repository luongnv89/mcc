//! The table `mcc transcripts` prints: bars, columns that give way on a
//! narrow terminal, one block per record on a phone's, and tab-separated
//! lines into a pipe.

use console::{measure_text_width, style};

use crate::ui;

/// Below this width every record is a block of its own.
pub const STACKED_BELOW: usize = 60;
const GAP: &str = "  ";
/// The narrowest a name wraps to inside a table.
const MIN_NAME: usize = 28;

#[derive(Debug, Clone)]
pub struct Column {
    pub header: &'static str,
    pub right: bool,
    /// On a terminal too narrow for every column the lowest goes first;
    /// `None` never does.
    pub keep: Option<u8>,
}

impl Column {
    pub fn left(header: &'static str) -> Self {
        Self {
            header,
            right: false,
            keep: None,
        }
    }

    pub fn right(header: &'static str) -> Self {
        Self {
            right: true,
            ..Self::left(header)
        }
    }

    pub fn keep(self, rank: u8) -> Self {
        Self {
            keep: Some(rank),
            ..self
        }
    }
}

#[derive(Debug, Clone)]
pub enum Cell {
    Text(String),
    /// A percentage, drawn as a bar where there is room.
    Share(f64),
}

impl Cell {
    fn plain(&self) -> String {
        match self {
            Cell::Text(t) => t.clone(),
            Cell::Share(p) => percent(*p),
        }
    }

    /// The cell `w` columns wide at least, a share with a bar of `bar` cells.
    fn styled(&self, bar: usize) -> String {
        match self {
            Cell::Share(p) if bar > 0 => format!("{} {:>4}", share_bar(*p, bar), percent(*p)),
            c => ui::visible(&c.plain()),
        }
    }
}

fn percent(p: f64) -> String {
    format!("{p:.0}%")
}

/// `██░░░░░░░░` for 20%. Unlike [`ui::meter`] a high share is no warning, so
/// the bar is green all the way.
fn share_bar(percent: f64, width: usize) -> String {
    let filled = ((percent.clamp(0.0, 100.0) / 100.0 * width as f64).round() as usize).min(width);
    format!(
        "{}{}",
        style("█".repeat(filled)).green(),
        style("░".repeat(width - filled)).dim()
    )
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    /// The first column names the record.
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Cell>>,
    /// The column whose values wrap when they are too long: paths.
    pub wraps: usize,
}

/// What was printed, and the headers of the columns that did not fit.
#[derive(Debug, PartialEq)]
pub struct Rendered {
    pub lines: Vec<String>,
    pub hidden: Vec<&'static str>,
}

impl Table {
    /// One line per record, its fields separated by tabs, without a header:
    /// what a pipe gets, whatever the terminal's width.
    pub fn plain(&self) -> Vec<String> {
        self.rows
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| ui::visible(&c.plain().replace('\\', "\\\\")))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect()
    }

    /// The table for a terminal `width` columns wide.
    pub fn styled(&self, width: usize) -> Rendered {
        if width >= STACKED_BELOW {
            let mut order: Vec<usize> = (0..self.columns.len())
                .filter(|&i| self.columns[i].keep.is_some())
                .collect();
            order.sort_by_key(|&i| self.columns[i].keep);
            // A shorter bar first, then fewer columns, then no bar.
            let layouts = [(10, 0), (5, 0)]
                .into_iter()
                .chain((1..=order.len()).map(|n| (5, n)))
                .chain([(0, order.len())]);
            // Whole names if any layout has room for them, else wrapped ones:
            // one long path must not turn a wide table into blocks.
            for (wrapped, (bar, dropped)) in [false, true]
                .into_iter()
                .flat_map(|w| layouts.clone().map(move |l| (w, l)))
            {
                let shown: Vec<usize> = (0..self.columns.len())
                    .filter(|i| !order[..dropped].contains(i))
                    .collect();
                let mut lines = self.aligned(&shown, bar, usize::MAX);
                let widest = |lines: &[String]| {
                    lines
                        .iter()
                        .map(|l| measure_text_width(l))
                        .max()
                        .unwrap_or(0)
                };
                if wrapped {
                    let names = self
                        .rows
                        .iter()
                        .map(|r| measure_text_width(&r[self.wraps].styled(0)));
                    let rest = widest(&lines)
                        - names
                            .max()
                            .unwrap_or(0)
                            .max(self.columns[self.wraps].header.len());
                    let room = width.saturating_sub(rest);
                    if room < MIN_NAME {
                        continue;
                    }
                    lines = self.aligned(&shown, bar, room);
                }
                if widest(&lines) <= width {
                    let mut hidden = order[..dropped].to_vec();
                    hidden.sort_unstable();
                    return Rendered {
                        lines,
                        hidden: hidden.iter().map(|&i| self.columns[i].header).collect(),
                    };
                }
            }
        }
        Rendered {
            lines: self.stacked(width),
            hidden: Vec::new(),
        }
    }

    /// The header and the rows, the column that wraps `wrap_at` wide at most.
    fn aligned(&self, shown: &[usize], bar: usize, wrap_at: usize) -> Vec<String> {
        let mut rows: Vec<Vec<String>> = Vec::new();
        for r in &self.rows {
            let mut parts = wrap(&r[self.wraps].styled(0), wrap_at).into_iter();
            let mut first = parts.next();
            rows.push(
                shown
                    .iter()
                    .map(|&i| match i == self.wraps {
                        true => first.take().unwrap_or_default(),
                        false => r[i].styled(bar),
                    })
                    .collect(),
            );
            rows.extend(parts.map(|more| {
                shown
                    .iter()
                    .map(|&i| {
                        if i == self.wraps {
                            more.clone()
                        } else {
                            String::new()
                        }
                    })
                    .collect()
            }));
        }
        let widths: Vec<usize> = shown
            .iter()
            .enumerate()
            .map(|(n, &i)| {
                rows.iter()
                    .map(|r| measure_text_width(&r[n]))
                    .chain([self.columns[i].header.len()])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let line = |cells: Vec<String>| {
            cells
                .into_iter()
                .zip(shown.iter().zip(&widths))
                .map(|(c, (&i, w))| {
                    let pad = " ".repeat(w - measure_text_width(&c));
                    if self.columns[i].right {
                        pad + &c
                    } else {
                        c + &pad
                    }
                })
                .collect::<Vec<_>>()
                .join(GAP)
                .trim_end()
                .to_string()
        };
        let head = line(
            shown
                .iter()
                .map(|&i| self.columns[i].header.to_string())
                .collect(),
        );
        std::iter::once(style(head).bold().to_string())
            .chain(rows.into_iter().map(line))
            .collect()
    }

    /// A block per record: its name, then each other field as
    /// `  label  value`. Nothing is left out; what is too long wraps.
    fn stacked(&self, width: usize) -> Vec<String> {
        const BAR: usize = 14;
        const MIN_BAR: usize = 5;
        let label = self.columns[1..]
            .iter()
            .map(|c| c.header.len())
            .max()
            .unwrap_or(0);
        let indent = 2 + label + GAP.len();
        let mut out = Vec::new();
        for (n, row) in self.rows.iter().enumerate() {
            if n > 0 {
                out.push(String::new());
            }
            out.extend(
                wrap(&row[0].styled(0), width)
                    .into_iter()
                    .map(|l| style(l).bold().to_string()),
            );
            for (col, cell) in self.columns.iter().zip(row).skip(1) {
                let room = width.saturating_sub(indent).max(1);
                // The bar's " 100%" takes five.
                let bar = room.saturating_sub(5).min(BAR);
                let value = match cell {
                    Cell::Share(_) if bar >= MIN_BAR => vec![cell.styled(bar)],
                    c => wrap(&c.styled(0), room),
                };
                for (i, v) in value.into_iter().enumerate() {
                    let name = if i == 0 { col.header } else { "" }.to_lowercase();
                    out.push(format!(
                        "  {}{GAP}{v}",
                        style(format!("{name:<label$}")).dim()
                    ));
                }
            }
        }
        out
    }
}

/// `text` cut into lines at most `width` columns wide. Paths have no word
/// boundaries worth keeping, so it breaks anywhere.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = measure_text_width(c.encode_utf8(&mut [0; 4]));
        if used + w > width && used > 0 {
            lines.push(String::new());
            used = 0;
        }
        lines.last_mut().expect("never empty").push(c);
        used += w;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Cell {
        Cell::Text(s.into())
    }

    fn table(names: &[&str]) -> Table {
        Table {
            wraps: 0,
            columns: vec![
                Column::left("PROJECT"),
                Column::left("SHARE"),
                Column::right("SIZE"),
                Column::right("DETAILS").keep(0),
                Column::right("SESSIONS"),
                Column::left("LAST").keep(1),
            ],
            rows: names
                .iter()
                .map(|n| {
                    vec![
                        text(n),
                        Cell::Share(20.4),
                        text("4.2 GB"),
                        text("3.3 GB"),
                        text("301"),
                        text("2d ago"),
                    ]
                })
                .collect(),
        }
    }

    #[test]
    fn a_wide_terminal_gets_every_column() {
        let r = table(&["work", "personal"]).styled(100);
        assert!(r.hidden.is_empty());
        assert_eq!(
            r.lines,
            [
                "PROJECT   SHARE              SIZE  DETAILS  SESSIONS  LAST",
                "work      ██░░░░░░░░  20%  4.2 GB   3.3 GB       301  2d ago",
                "personal  ██░░░░░░░░  20%  4.2 GB   3.3 GB       301  2d ago",
            ]
        );
    }

    #[test]
    fn no_line_is_wider_than_the_terminal_and_no_field_is_lost() {
        let long = "~/workspace/montimage/mmt/security-rule-generator";
        let wide = "~/日本語/プロジェクト/とても長い名前のフォルダ";
        for names in [&["work"][..], &[long], &[wide, "a"]] {
            let t = table(names);
            for width in [120, 80, 60, 59, 40, 24, 20] {
                let r = t.styled(width);
                for l in &r.lines {
                    assert!(measure_text_width(l) <= width, "{width}: {l:?}");
                }
                let all = r.lines.join("\n");
                for f in ["4.2 GB", "20%", "301"] {
                    assert!(all.contains(f), "{width}: no {f} in\n{all}");
                }
                for (header, field) in [("DETAILS", "3.3 GB"), ("LAST", "2d ago")] {
                    assert!(
                        all.contains(field) != r.hidden.contains(&header),
                        "{width}: {header} is neither shown nor named\n{all}"
                    );
                }
                // Every character of the name, wherever it wrapped.
                let mut rest = all.chars();
                assert!(
                    names[0].chars().all(|c| rest.any(|a| a == c)),
                    "{width}:\n{all}"
                );
            }
        }
    }

    #[test]
    fn a_long_name_wraps_inside_the_table() {
        let name = "~/a/very/long/path/that/goes/on/and/on/and/on/and/on/and/on/for/ever";
        let r = table(&[name, "~/b"]).styled(80);
        assert!(r.lines[0].starts_with("PROJECT"), "{:?}", r.lines);
        assert_eq!(r.lines.len(), 5, "{:?}", r.lines);
        let joined: String = r.lines[1..4]
            .iter()
            .map(|l| l.split("  ").next().unwrap())
            .collect();
        assert_eq!(joined, name);
    }

    /// The session view: a path in the second column wraps, not the id.
    #[test]
    fn another_column_can_wrap() {
        let path = "~/workspace/montimage/mmt/security-rule-generator/and/further/down";
        let t = Table {
            columns: vec![
                Column::left("SESSION"),
                Column::left("PROJECT"),
                Column::left("ACCOUNT").keep(2),
                Column::right("SIZE"),
                Column::right("DETAILS").keep(0),
                Column::left("LAST").keep(1),
            ],
            rows: vec![
                ["0a0a0a0a", path, "work + lab", "1.4 GB", "1.1 GB", "2d ago"]
                    .map(text)
                    .to_vec(),
            ],
            wraps: 1,
        };
        for width in [120, 80, 60, 59, 40, 24, 20] {
            let r = t.styled(width);
            let all = r.lines.join("\n");
            for l in &r.lines {
                assert!(measure_text_width(l) <= width, "{width}: {l:?}");
            }
            assert!(
                all.contains("0a0a0a0a") && all.contains("1.4 GB"),
                "{width}:\n{all}"
            );
            for (header, field) in [
                ("ACCOUNT", "work"),
                ("DETAILS", "1.1 GB"),
                ("LAST", "2d ago"),
            ] {
                let shown = all.replace(path, "").contains(field);
                assert!(
                    shown || r.hidden.contains(&header),
                    "{width}: {header}\n{all}"
                );
            }
        }
    }

    #[test]
    fn details_go_before_last() {
        let name = "x".repeat(30);
        let t = table(&[&name]);
        let hidden: Vec<_> = (60..110).rev().map(|w| t.styled(w).hidden).collect();
        assert_eq!(hidden.first(), Some(&vec![]));
        assert!(hidden.contains(&vec!["DETAILS"]));
        assert_eq!(hidden.last(), Some(&vec!["DETAILS", "LAST"]));
    }

    #[test]
    fn stacked_records() {
        let r = table(&["work", "lab"]).styled(40);
        assert_eq!(
            r.lines[..8],
            [
                "work",
                "  share     ███░░░░░░░░░░░  20%",
                "  size      4.2 GB",
                "  details   3.3 GB",
                "  sessions  301",
                "  last      2d ago",
                "",
                "lab",
            ]
        );
    }

    #[test]
    fn plain_lines_keep_their_fields_whatever_the_name_holds() {
        let t = table(&["a\tb\x1b[31m\\n"]);
        assert_eq!(
            t.plain(),
            ["a\\tb\\x1b[31m\\\\n\t20%\t4.2 GB\t3.3 GB\t301\t2d ago"]
        );
        let styled = t.styled(100).lines.join("\n");
        assert!(
            !styled.contains('\x1b') && !styled.contains('\t'),
            "{styled:?}"
        );
    }
}
