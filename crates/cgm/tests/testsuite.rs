//! Conformance against the shared corpus when the cgm-testsuite checkout
//! is present: every fixture frames without panicking, and valid streams
//! yield exactly the element count the generator recorded.

use std::fs;
use std::path::{Path, PathBuf};

use eikogram_cgm::Document;

fn suite_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CGM_TESTSUITE") {
        return Some(PathBuf::from(path));
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find_map(|dir| {
            let candidate = dir.join("cgm-testsuite");
            (candidate
                .join("expectations")
                .join("manifest.json")
                .exists())
            .then_some(candidate)
        })
}

#[test]
fn the_shared_corpus_frames_the_expected_elements() {
    let Some(suite) = suite_dir() else {
        eprintln!("skipping: no cgm-testsuite checkout next to this repo");
        return;
    };
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(suite.join("expectations").join("manifest.json"))
            .expect("manifest is readable"),
    )
    .expect("manifest is valid JSON");
    let corpus = suite.join("corpus");

    let mut checked = 0;
    for fixture in fs::read_dir(corpus.join("synthetic")).expect("synthetic directory is readable")
    {
        {
            let path = fixture.expect("fixture is readable").path();
            let relative = format!(
                "synthetic/{}",
                path.file_name().expect("fixture name").to_string_lossy()
            );
            let Some(entry) = manifest["fixtures"].get(&relative) else {
                panic!("{relative}: missing from the manifest");
            };
            let bytes = fs::read(&path).expect("fixture is readable");
            let result = Document::parse(&bytes);
            checked += 1;

            match (entry["status"].as_str().expect("manifest status"), result) {
                ("error", Err(_)) => {}
                ("error", Ok(_)) => {
                    panic!("{relative}: the suite expects a typed rejection; eikogram-cgm-rs accepted it")
                }
                ("ok", Err(error)) => panic!(
                    "{relative}: the suite expects a clean framing; eikogram-cgm-rs failed with {error}"
                ),
                ("ok", Ok(document)) => {
                    let expected = entry["elements"].as_i64().expect("element count");
                    let actual = document.elements().len() as i64;
                    assert_eq!(
                        actual, expected,
                        "{relative}: element count differs from the manifest"
                    );
                }
                (other, _) => panic!("{relative}: unknown status {other}"),
            }
        }
    }
    assert!(
        checked >= 5,
        "the corpus unexpectedly shrank: only {checked} fixtures"
    );
}
