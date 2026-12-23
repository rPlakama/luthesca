use super::*;

#[test]
fn ao3_tag_param_round_trips_special_characters() {
    let samples = [
        "A/B & C.D?E#F",
        "Harry Potter - J. K. Rowling",
        "Alternate Universe - Coffee Shops & Cafés",
        "Slow Burn",
        "Dr. Who / River Song? #1",
    ];
    for sample in samples {
        let encoded = ao3_tag_param(sample);
        assert_eq!(unescape_ao3_tag_param(&encoded), sample);
    }
}

#[test]
fn extracts_redirect_path_and_canonical_tag() {
    let rel = extract_tag_redirect_path("/tags/A*s*B%20*a*%20C/works?page=2").unwrap();
    assert_eq!(rel, "/tags/A*s*B%20*a*%20C/works?page=2");
    assert_eq!(
        extract_canonical_tag_from_path(&rel).as_deref(),
        Some("A/B & C")
    );

    let abs = extract_tag_redirect_path(
        "https://archiveofourown.org/tags/Alternate%20Universe%20-%20Canon%20Divergence/works",
    )
    .unwrap();
    assert_eq!(
        extract_canonical_tag_from_path(&abs).as_deref(),
        Some("Alternate Universe - Canon Divergence")
    );

    assert!(extract_tag_redirect_path("https://archiveofourown.org/users/login").is_none());
}

#[tokio::test]
async fn autocomplete_falls_back_to_local_tags_respecting_restricted_isolation() {
    use std::sync::Arc;

    use crate::config::Ao3Config;
    use crate::crypto::PlaintextTestCipher;
    use crate::db::Ao3Db;
    use crate::parser::work::WorkPage;

    let db = Ao3Db::open_in_memory().await.unwrap();
    let cfg = Ao3Config {
        // Disabled forces offline local fallback without touching network.
        enabled: false,
        ..Ao3Config::default()
    };
    let svc = Ao3Service::from_db(db, cfg, Arc::new(PlaintextTestCipher))
        .await
        .unwrap();

    let public_tags: Vec<String> = (1..=30).map(|i| format!("Slow Tag {i:02}")).collect();
    let public_work = WorkPage {
        ao3_id: "1".into(),
        title: "Public Work".into(),
        authors: vec!["Alice".into()],
        summary: None,
        fandoms: vec!["Steampunk".into()],
        relationships: vec![],
        characters: vec![],
        additional_tags: public_tags,
        warnings: vec![],
        categories: vec![],
        rating: None,
        language: None,
        published_at: None,
        complete: None,
        word_count: None,
        kudos: None,
        comment_count: None,
        hits: None,
        bookmarks: None,
        chapter_count: 1,
        chapters: vec![],
        comment_form_present: false,
        restricted: false,
    };
    let restricted_work = WorkPage {
        ao3_id: "2".into(),
        title: "Restricted Work".into(),
        authors: vec!["SecretAuthor".into()],
        summary: None,
        fandoms: vec!["Secret Fandom".into()],
        relationships: vec![],
        characters: vec![],
        additional_tags: vec!["Secret Vault Tag".into()],
        warnings: vec![],
        categories: vec![],
        rating: None,
        language: None,
        published_at: None,
        complete: None,
        word_count: None,
        kudos: None,
        comment_count: None,
        hits: None,
        bookmarks: None,
        chapter_count: 1,
        chapters: vec![],
        comment_form_present: false,
        restricted: true,
    };
    svc.save_work_to_db(&public_work).await.unwrap();
    svc.save_work_to_db(&restricted_work).await.unwrap();
    sqlx::query(
        "INSERT INTO ao3_restricted_access (account_id, work_id, verified_at) VALUES (1, '2', 100)",
    )
    .execute(svc.db().pool())
    .await
    .unwrap();

    // Truncates to 25 hits.
    let hits = svc.autocomplete(None, "freeform", "slow").await.unwrap();
    assert_eq!(hits.len(), 25);

    // Restricted tag is invisible to anonymous & account 2.
    let anon_secret = svc.autocomplete(None, "freeform", "secret").await.unwrap();
    assert!(anon_secret.is_empty());
    let acct2_secret = svc
        .autocomplete(Some(2), "freeform", "secret")
        .await
        .unwrap();
    assert!(acct2_secret.is_empty());

    // Account 1 with verified access sees the restricted tag.
    let acct1_secret = svc
        .autocomplete(Some(1), "freeform", "secret")
        .await
        .unwrap();
    assert_eq!(acct1_secret.len(), 1);
    assert_eq!(acct1_secret[0].name, "Secret Vault Tag");
}
