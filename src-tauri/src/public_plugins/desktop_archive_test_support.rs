// Shared by the native Windows staging and signed Mac archive acceptance tests.
pub(super) fn verify_published_candidates(mut inspect: impl FnMut(&std::path::Path) -> (String, String)) {
    use sha2::{Digest, Sha256};
    use std::{collections::BTreeSet, fs, path::PathBuf};

    let root = PathBuf::from(std::env::var_os("UIPILOT_DESKTOP_CANDIDATES").expect("supply the candidate directory"));
    assert!(root.is_absolute());
    let root = root.canonicalize().unwrap();
    let expected: BTreeSet<String> = ["clipboard-history", "notes", "ocr", "pomodoro", "translate"].into_iter()
        .map(|slug| format!("com.uipilot.{slug}")).collect();
    let mut actual = BTreeSet::new();
    let mut sums = Vec::new();
    for entry in fs::read_dir(&root).unwrap() {
        let entry = entry.unwrap();
        let filename = entry.file_name().into_string().unwrap();
        if filename == "SHA256SUMS" { continue; }
        assert!(filename.ends_with("-desktop-candidate.uipilot-plugin") && entry.file_type().unwrap().is_file());
        let path = entry.path();
        let digest = format!("{:x}", Sha256::digest(fs::read(&path).unwrap()));
        let (id, version) = inspect(&path);
        assert_eq!(filename, format!("{id}-{version}-desktop-candidate.uipilot-plugin"));
        assert!(actual.insert(id));
        println!("{digest}  {filename}");
        sums.push(format!("{digest}  {filename}"));
    }
    assert_eq!(actual, expected);
    sums.sort();
    let ledger = fs::read_to_string(root.join("SHA256SUMS")).unwrap();
    let mut declared: Vec<_> = ledger.lines().collect();
    declared.sort();
    assert_eq!(sums, declared);
}
