use serafin_engine::lyrics::*;

#[test]
fn credit_lines_go_whatever_markers_they_carry() {
    let text = "[00:01.00]{agent:v1}Lyrics by Someone\n[00:02.00]{bg}Synced by x\nv2: music by y\n[Synced by z]\n[00:03.00]written in the stars\n<a:1:2>\n";
    assert_eq!(drop_credits(text), "[00:03.00]written in the stars\n<a:1:2>\n");
}

#[test]
fn titles_lose_brackets() {
    assert_eq!(clean_title("Idol (Official Video) [4K]"), "Idol");
    assert_eq!(clean_title("夜に駆ける (Live)"), "夜に駆ける");
}

#[test]
fn kana_tells_japanese_from_chinese() {
    assert!(is_japanese("夜に駆ける") && !is_chinese("夜に駆ける"));
    assert!(is_chinese("月亮代表我的心"));
    assert!(!is_japanese("hello") && !is_chinese(""));
}
