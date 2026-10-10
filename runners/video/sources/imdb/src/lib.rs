pub fn title(id: &str) -> Option<String> {
    let digits = id.strip_prefix("tt")?;
    ((7..=24).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| format!("com.imdb://title/{id}"))
}

#[cfg(test)]
mod tests {
    use super::title;

    #[test]
    fn titles_need_the_tt_prefix_and_seven_to_twenty_four_digits() {
        assert_eq!(
            title("tt0000123").as_deref(),
            Some("com.imdb://title/tt0000123")
        );
        for invalid in [
            "tt12",
            "0000123",
            "tt0000123456789012345678901",
            "tt000012a",
        ] {
            assert!(title(invalid).is_none(), "{invalid}");
        }
    }
}
