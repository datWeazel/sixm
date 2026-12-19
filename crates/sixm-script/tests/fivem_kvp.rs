use std::fs;
use std::path::PathBuf;

use serde_json::json;
use sixm_script::fivem::Info;
use sixm_script::{Limits, Vm};

#[test]
fn failed_kvp_changes_can_be_retried_and_do_not_leak_into_other_saves() {
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("sixm-kvp-retry-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let scratch = Scratch(dir);
    for (side, limits) in [("CLIENT", Limits::CLIENT), ("SERVER", Limits::SERVER)] {
        let file = scratch.0.join(format!("{side}.json"));
        let open = || {
            let vm = Vm::new("prefs", limits, |_| {}).unwrap();
            vm.set(side, true).unwrap();
            vm.fivem_kvp(file.clone()).unwrap();
            vm.enable_fivem(&Info::default()).unwrap();
            vm
        };
        let vm = open();
        let refused = |change| {
            let err = vm.load_fivem("change.lua", change).unwrap_err();
            assert!(err.contains("not kept"), "{err}");
        };
        let insert = "SetResourceKvp('mode', 'old')";
        let absent = "return GetResourceKvpString('mode') == nil";
        // A directory in the way lets the temporary write succeed but blocks the rename.
        fs::create_dir(&file).unwrap();
        refused(insert);
        fs::remove_dir(&file).unwrap();
        assert_eq!(vm.eval(absent).unwrap(), json!(true));
        vm.load_fivem("retry.lua", insert).unwrap();
        let get = "return GetResourceKvpString('mode')";
        assert_eq!(open().eval(get).unwrap(), json!("old"));

        // Block the temporary write. Neither an update nor a delete should stick.
        let new = file.with_extension("new");
        fs::create_dir(&new).unwrap();
        let update = "SetResourceKvp('mode', 'new')";
        let delete = "DeleteResourceKvp('mode')";
        for change in [update, delete] {
            refused(change);
            assert_eq!(vm.eval(get).unwrap(), json!("old"));
        }
        fs::remove_dir(&new).unwrap();
        vm.load_fivem("other.lua", "SetResourceKvpInt('score', 1)")
            .unwrap();
        let both = "return {GetResourceKvpString('mode'), GetResourceKvpInt('score')}";
        assert_eq!(open().eval(both).unwrap(), json!(["old", 1]));
        vm.load_fivem("retry.lua", delete).unwrap();
        assert_eq!(open().eval(absent).unwrap(), json!(true));
    }
}
