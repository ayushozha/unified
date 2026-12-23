use super::*;

fn put(store: &DurableStore, name: &str) -> Result<u64, StoreError> {
    let write = Write {
        key: Key::new("world", name),
        expect: None,
        value: Some(name.as_bytes().into()),
    };
    store.commit(&[write], None)
}

/// Replace the log's descriptor with a read-only one, so writes fail.
fn break_disk(store: &DurableStore, dir: &Path) {
    store.log.lock().unwrap().file = File::open(dir.join("state.log")).unwrap();
}

#[test]
fn failed_write_is_in_doubt_then_unavailable_until_reopened() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    put(&store, "before").unwrap();
    let lease = store
        .acquire(&Key::new("world", "before"), "a", Duration::from_secs(60))
        .unwrap();
    break_disk(&store, dir.path());

    assert_eq!(put(&store, "during"), Err(StoreError::InDoubt));
    assert_eq!(put(&store, "after"), Err(StoreError::Unavailable));
    assert_eq!(store.renew(&lease), Err(StoreError::Unavailable));
    assert_eq!(
        store.get(&Key::new("world", "before")),
        Err(StoreError::Unavailable)
    );
    drop(store);

    let (store, recovery) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    assert_eq!((recovery.records, recovery.leases), (1, 1));
    put(&store, "after").unwrap();
}

#[test]
fn every_waiter_hears_about_a_failed_flush() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    break_disk(&store, dir.path());
    std::thread::scope(|scope| {
        for i in 0..8 {
            let store = &store;
            scope.spawn(move || {
                let result = put(store, &i.to_string());
                assert!(
                    matches!(result, Err(StoreError::InDoubt | StoreError::Unavailable)),
                    "{result:?}"
                );
            });
        }
    });
}

#[test]
fn failed_compaction_keeps_the_old_log() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    // A directory in the way of the temporary file makes compaction fail.
    fs::create_dir(dir.path().join("state.log.tmp")).unwrap();
    let key = Key::new("world", "big");
    let value: Arc<[u8]> = vec![7; MAX_COMMIT / 2].into();
    let mut version = None;
    for _ in 0..20 {
        let write = Write {
            key: key.clone(),
            expect: version,
            value: Some(value.clone()),
        };
        version = Some(store.commit(&[write], None).unwrap());
    }
    drop(store);
    let (store, recovery) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    assert_eq!(recovery.dropped_bytes, 0);
    assert_eq!(store.get(&key).unwrap().map(|r| r.version), version);
}
