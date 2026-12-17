use std::fs;

use porchetta::engine::resolver::PanickingResolver;
use porchetta::store::{Branch, PorchettaStore};

use super::support::*;

#[cfg(unix)]
#[test]
fn literal_backslashes_and_directory_separators_round_trip_independently() {
    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let origin = path(&temp, "origin");
    let home = path(&temp, "home");
    let dest = path(&temp, "dest");
    let store = init_store(
        &origin,
        br#"return {topics = { units = {root = "units", paths = {"."}} }}"#,
    );
    let files = [
        (r"units/app\x2dsettings.d/override.conf", "escaped"),
        ("units/app/x2dsettings.d/override.conf", "nested"),
    ];
    for (name, content) in files {
        let file = home.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }
    store
        .sync_at(&home, false, true, &[], &PanickingResolver)
        .unwrap();
    let clone = clone_store(&origin, &path(&temp, "clone"));
    clone
        .sync_at(&dest, false, true, &[], &PanickingResolver)
        .unwrap();
    for (name, content) in files {
        assert_eq!(read(&dest.join(name)), content);
    }
}

#[cfg(unix)]
#[test]
fn executable_bit_survives_clone_and_mode_only_updates() {
    use std::os::unix::fs::PermissionsExt;

    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let origin = path(&temp, "origin");
    let home = path(&temp, "home");
    let dest = path(&temp, "dest");
    let store = init_store(
        &origin,
        br#"return {topics = { bin = {root = "bin", paths = {"."},
            to_repo = function(_, content) return content:gsub(" # local", "") end
        } }}"#,
    );
    fs::create_dir_all(home.join("bin")).unwrap();
    let src = home.join("bin/run");
    let restored = dest.join("bin/run");
    fs::write(&src, "echo hello").unwrap();
    let publish = |mode| {
        fs::set_permissions(&src, fs::Permissions::from_mode(mode)).unwrap();
        store
            .sync_at(&home, false, true, &[], &PanickingResolver)
            .unwrap();
    };
    publish(0o755);
    let clone = clone_store(&origin, &path(&temp, "clone"));
    let pull = || {
        clone
            .sync_at(&dest, false, false, &[], &PanickingResolver)
            .unwrap();
    };
    let mode = || fs::metadata(&restored).unwrap().permissions().mode() & 0o777;
    pull();
    assert_ne!(mode() & 0o100, 0);

    fs::set_permissions(&restored, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&restored, "echo hello # local").unwrap();
    publish(0o644);
    pull();
    assert_eq!(mode(), 0o600);
    publish(0o755);
    pull();
    assert_eq!(mode(), 0o700);
    assert_eq!(read(&restored), "echo hello # local");
}

#[test]
fn origin_and_named_remote_handle_same_heads_fast_forwards_and_local_ahead() {
    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let origin_path = path(&temp, "origin");
    let backup_path = path(&temp, "backup");
    let local_path = path(&temp, "local");
    let home = path(&temp, "home");

    let origin = init_store(&origin_path, BASIC_MANIFEST);
    commit_topic_files(&origin, "test", &[("config.txt", "base\n")], "seed test");
    commit_topic_files(&origin, "same", &[("config.txt", "same\n")], "seed same");
    clone_store(&origin_path, &backup_path);
    let local = clone_store(&origin_path, &local_path);
    assert!(
        local
            .remotes()
            .unwrap()
            .iter()
            .any(|r| r.name() == "origin"),
        "clone should retain origin compatibility"
    );
    local.add_remote("backup", backup_path.as_str()).unwrap();
    drop(local);

    let local = sync_with(&local_path, &home, PanickingResolver, false, false).unwrap();
    assert_eq!(read(&home.join(".config/test/config.txt")), "base\n");
    let unchanged = topic_head(&local, "same");

    let backup = PorchettaStore::load_at(&backup_path).unwrap();
    let backup_ahead = commit_topic_files(
        &backup,
        "test",
        &[("config.txt", "from backup\n")],
        "backup ahead",
    );
    local
        .sync_at(&home, false, false, &[], &PanickingResolver)
        .unwrap();

    assert_eq!(topic_head(&local, "test"), backup_ahead);
    assert_eq!(read(&home.join(".config/test/config.txt")), "from backup\n");
    assert_eq!(
        topic_head(&local, "same"),
        unchanged,
        "same heads must stay unchanged"
    );
    assert_eq!(topic_head(&origin, "test"), backup_ahead);
    fs::write(home.join(".config/test/config.txt"), "local ahead\n").unwrap();
    local
        .sync_at(&home, false, false, &[], &PanickingResolver)
        .unwrap();
    let local_ahead = topic_head(&local, "test");
    assert_ne!(local_ahead, backup_ahead);
    assert_eq!(topic_head(&origin, "test"), local_ahead);
    assert_eq!(topic_head(&backup, "test"), local_ahead);
}

#[test]
fn undeclared_and_system_refs_are_never_transferred_and_clone_ignores_system() {
    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let origin_path = path(&temp, "origin");
    let backup_path = path(&temp, "backup");
    let local_path = path(&temp, "local");
    let home = path(&temp, "home");

    let origin = init_store(&origin_path, SINGLE_TOPIC_MANIFEST);
    let test_head = commit_topic_files(&origin, "test", &[("config.txt", "test\n")], "seed test");
    let orphan_base = commit_topic_files(
        &origin,
        "orphan",
        &[("config.txt", "orphan\n")],
        "seed orphan",
    );
    origin
        .update_heads(&[(Branch::system("source-host", "test"), test_head)])
        .unwrap();

    let backup = clone_store(&origin_path, &backup_path);
    let local = clone_store(&origin_path, &local_path);
    assert_eq!(
        local.head(&Branch::system("source-host", "test")).unwrap(),
        None,
        "clone must ignore system refs"
    );
    assert_eq!(
        backup.head(&Branch::system("source-host", "test")).unwrap(),
        None
    );
    local.add_remote("backup", backup_path.as_str()).unwrap();
    drop(local);

    let local = sync_with(&local_path, &home, PanickingResolver, false, false).unwrap();
    let orphan_new = commit_topic_files(
        &origin,
        "orphan",
        &[("config.txt", "origin changed orphan\n")],
        "advance undeclared",
    );
    local
        .sync_at(&home, false, false, &[], &PanickingResolver)
        .unwrap();

    assert_ne!(orphan_new, orphan_base);
    assert_eq!(topic_head(&local, "orphan"), orphan_base);
    assert_eq!(topic_head(&backup, "orphan"), orphan_base);
    assert_eq!(topic_head(&origin, "orphan"), orphan_new);

    let hostname = hostname::get().unwrap().to_string_lossy().into_owned();
    let origin_remote = local
        .remotes()
        .unwrap()
        .into_iter()
        .find(|remote| remote.name() == "origin")
        .unwrap();
    assert!(
        local
            .head(&Branch::system(&hostname, "test"))
            .unwrap()
            .is_some()
    );
    assert_eq!(
        local
            .remote_head(&origin_remote, &Branch::system(&hostname, "test"))
            .unwrap(),
        None
    );
    assert_eq!(
        origin.head(&Branch::system(&hostname, "test")).unwrap(),
        None
    );
    assert_eq!(
        backup.head(&Branch::system(&hostname, "test")).unwrap(),
        None
    );
}

#[test]
fn empty_remote_is_bootstrapped_by_fanout() {
    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let remote_path = path(&temp, "empty-remote");
    let local_path = path(&temp, "local");
    let home = path(&temp, "home");
    fs::create_dir_all(&home).unwrap();

    run_git(
        path(&temp, ".").as_path(),
        &["init", "--bare", remote_path.as_str()],
    );
    let local = init_store(&local_path, BASIC_MANIFEST);
    local.add_remote("backup", remote_path.as_str()).unwrap();
    drop(local);

    let local = sync_with(&local_path, &home, PanickingResolver, false, false).unwrap();

    let remote = PorchettaStore::load_at(&remote_path).unwrap();
    assert_eq!(
        remote.head(&Branch::Manifest).unwrap(),
        local.head(&Branch::Manifest).unwrap()
    );
}

#[test]
fn filtered_sync_publishes_only_selected_topics() {
    let _guard = remote_sync_test_guard();
    let temp = tempfile::tempdir().unwrap();
    let origin_path = path(&temp, "origin");
    let local_path = path(&temp, "local");
    let home = path(&temp, "home");

    let origin = init_store(&origin_path, BASIC_MANIFEST);
    commit_topic_files(&origin, "test", &[("config.txt", "base\n")], "seed test");
    commit_topic_files(&origin, "same", &[("config.txt", "same\n")], "seed same");
    let local = clone_store(&origin_path, &local_path);
    drop(local);

    let local = sync_with(&local_path, &home, PanickingResolver, false, false).unwrap();
    let same_before = topic_head(&local, "same");
    let origin_same = commit_topic_files(
        &origin,
        "same",
        &[("config.txt", "remote\n")],
        "diverge same",
    );
    assert_ne!(origin_same, same_before);

    fs::write(home.join(".config/test/config.txt"), "local test\n").unwrap();
    let test_before = topic_head(&local, "test");
    let err = local
        .sync_at(
            &home,
            false,
            true,
            &["nope".to_string()],
            &PanickingResolver,
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("Unknown topic(s) nope"), "{err}");
    assert!(err.contains("Manifest defines: same, test"), "{err}");
    assert_eq!(topic_head(&local, "test"), test_before);

    // Unfiltered publication would push the stale `same` branch and fail.
    local
        .sync_at(
            &home,
            false,
            false,
            &["test".to_string()],
            &PanickingResolver,
        )
        .unwrap();

    assert_eq!(topic_head(&local, "same"), same_before);
    assert_eq!(topic_head(&origin, "same"), origin_same);
    assert_eq!(topic_head(&origin, "test"), topic_head(&local, "test"));
}
