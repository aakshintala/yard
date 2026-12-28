//! The emoji Add reaction offers: every emoji Unicode defines (the `emojis` crate), each with the
//! name the picker's search finds it by.

use emojis::Emoji;

/// The emoji whose name holds every word of `search`, in Unicode's order. An empty search lists
/// each emoji once, with no skin-tone variant of it; a word finds the variants too, so "thumbs up
/// light" finds 👍🏻.
pub(crate) fn find(search: &str) -> Vec<(&'static str, &'static str)> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let all = emojis::iter().flat_map(|e| -> Vec<&'static Emoji> {
        match e.skin_tones() {
            Some(tones) if !words.is_empty() => tones.collect(),
            _ => vec![e],
        }
    });
    all.filter(|e| {
        let name = e.name().to_lowercase();
        words.iter().all(|w| name.contains(w.as_str()))
    })
    .map(|e| (e.as_str(), e.name()))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_by_every_word_and_an_empty_one_finds_all() {
        let all = find("");
        assert!(all.len() > 1500, "{}", all.len());
        assert!(all.contains(&("🐈", "cat")), "a cat");
        assert!(all.contains(&("🇺🇸", "flag: United States")));
        assert!(
            !all.iter().any(|(e, _)| *e == "👍🏻"),
            "variants wait for a search"
        );
        assert_eq!(find("Thumbs UP")[0], ("👍", "thumbs up"));
        assert!(find("heart").len() > 5);
        assert!(find("no such emoji").is_empty());
    }

    #[test]
    fn a_search_finds_a_flag_and_a_skin_tone_variant() {
        assert_eq!(find("united states"), vec![("🇺🇸", "flag: United States")]);
        assert!(find("thumbs up light").iter().any(|(e, _)| *e == "👍🏻"));
    }
}
