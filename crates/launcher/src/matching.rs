use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::apps::App;

const PRIMARY_WEIGHT: u32 = 2;

#[derive(Clone, Debug, Default)]
pub struct Searchable {
    pub primary: String,
    pub others: Vec<String>,
}

impl Searchable {
    pub fn app(app: &App) -> Searchable {
        let program = app
            .exec
            .first()
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_string());
        Searchable {
            primary: app.name.clone(),
            others: [app.generic.clone()]
                .into_iter()
                .chain(app.keywords.iter().cloned())
                .chain(program)
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub fn line(line: &str) -> Searchable {
        Searchable {
            primary: line.to_string(),
            others: Vec::new(),
        }
    }
}

pub fn rank(items: &[Searchable], query: &str) -> Vec<usize> {
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let pattern = Pattern::new(
        query,
        CaseMatching::Smart,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut score = |text: &str| pattern.score(Utf32Str::new(text, &mut buf), &mut matcher);
    let mut scored: Vec<(u32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let primary = score(&item.primary).map(|s| s.saturating_mul(PRIMARY_WEIGHT));
            let other = item.others.iter().filter_map(|o| score(o)).max();
            Some((primary.max(other)?, i))
        })
        .collect();
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    scored.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(all: &[&str]) -> Vec<Searchable> {
        all.iter().map(|l| Searchable::line(l)).collect()
    }

    #[test]
    fn an_empty_query_keeps_the_given_order() {
        assert_eq!(rank(&lines(&["b", "a"]), ""), [0, 1]);
    }

    #[test]
    fn equal_matches_keep_their_order_and_misses_are_dropped() {
        let items = lines(&["7\tfoo one", "8\tbar", "9\tfoo two"]);
        assert_eq!(rank(&items, "foo"), [0, 2]);
        assert!(rank(&items, "zzz").is_empty());
    }

    #[test]
    fn marks_are_matched_as_typed() {
        assert_eq!(rank(&lines(&["a", "!a$"]), "!a$"), [1]);
    }

    #[test]
    fn a_name_match_beats_a_keyword_match() {
        let items = [
            Searchable {
                primary: "Other".into(),
                others: vec!["term".into()],
            },
            Searchable::line("Terminal"),
        ];
        assert_eq!(rank(&items, "term"), [1, 0]);
    }
}
