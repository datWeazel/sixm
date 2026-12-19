use super::*;
use serde_json::json;
use std::fs;

#[test]
fn a_full_store_rejects_only_the_edit_that_would_put_it_over() {
    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("sixm-store-quota-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let dir = TempDir(dir);
    let file = dir.0.join("store.json");
    let mut full = json!({"pad": "", "item": "a", "score": 10, "spare": "room for another key"});
    let room = 4 * 1024 * 1024 - serde_json::to_vec(&full).unwrap().len();
    full["pad"] = json!("x".repeat(room));
    fs::write(&file, serde_json::to_vec(&full).unwrap()).unwrap();

    let open = || {
        let vm = Vm::new("quota", Limits::SERVER, |_| {}).unwrap();
        store_api(&vm, file.clone()).unwrap();
        vm
    };
    let vm = open();
    for edit in ["store.set('item', 'ab')", "store.set('extra', true)"] {
        let err = vm.load("edit.lua", edit).unwrap_err();
        assert!(err.contains("the store is full"), "{err}");
        let check = "return {store.get('item'), store.get('extra') == nil}";
        assert_eq!(vm.eval(check).unwrap(), json!(["a", true]));
    }

    // This still fits exactly. Freeing space later must not save either rejected edit.
    vm.load("score.lua", "store.set('score', 11)").unwrap();
    assert_eq!(crate::store::read(&file).unwrap().len(), 4 * 1024 * 1024);
    vm.load("clear.lua", "store.set('spare', nil)").unwrap();
    assert!(crate::store::flush(Duration::from_secs(10)));
    let check = "return {store.get('item'), store.get('extra') == nil, store.get('score'), store.get('spare') == nil}";
    assert_eq!(open().eval(check).unwrap(), json!(["a", true, 11, true]));
}
