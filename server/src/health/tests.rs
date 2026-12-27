use super::*;
fn reading(t: i64, v: u32) -> Sample {
    Sample {
        at: t,
        values: [Some(v); METRICS],
        memory: Some(1000),
        disk: Some(10000),
        ..Default::default()
    }
}
#[test]
fn tiers_preserve_extremes_weights_gaps_and_expire() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = history::Store::open(dir.path()).unwrap();
    let t = 1_800_000_000;
    for (offset, value) in [(0, 1), (5, 8), (15, 0), (35, 7), (95, 14)] {
        let mut s = reading(t + offset, value);
        if offset != 0 {
            s.values[LOAD] = None;
        }
        db.record(&s, &[Kind::Disk], None).unwrap();
    }
    for offset in [3700, 86500, 605200, 2591900] {
        let now = t + offset;
        db.record(&reading(now, 9), &[], None).unwrap();
        let history = db.range(now, 4).unwrap();
        assert_eq!(history.points[0].1[CPU], Some([0, 6, 14]));
        assert_eq!(history.points[0].1[LOAD], Some([1, 1, 1]));
        assert_eq!(history.events.len(), 5);
        assert!(history.points.len() < 7);
    }
    db.record(&reading(t + 2593000, 0), &[], None).unwrap();
    let history = db.range(t + 2593000, 4).unwrap();
    assert!(history.events.is_empty());
    assert!(history.points[0].0 > t);
}
#[test]
fn pressure_requires_persistence_survives_restart_and_rearms() {
    let mut state = incident::State::default();
    let mut events = vec![];
    for t in (0..=90).step_by(5) {
        state.observe(&reading(t, 40), &mut events)
    }
    assert_eq!(events, vec![Kind::Started, Kind::Disk]);
    state = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
    for t in (100..=240).step_by(5) {
        state.observe(&reading(t, 550), &mut events)
    }
    assert_eq!(state.active().len(), 1);
    for t in (245..=375).step_by(5) {
        state.observe(&reading(t, 800), &mut events)
    }
    assert!(state.active().is_empty());
    assert_eq!(events.last(), Some(&Kind::DiskRecovered));
    assert_eq!(events.iter().filter(|e| **e == Kind::Disk).count(), 1);
}
#[test]
fn only_bounded_ranges_and_explicit_process_scans() {
    assert_eq!(query("range=604800&processes=1"), Some((Some(3), true)));
    for q in [
        "range=0",
        "range=3600&range=3600",
        "path=/etc",
        "processes=true",
    ] {
        assert_eq!(query(q), None)
    }
    assert_eq!(query(""), Some((None, false)));
}
#[test]
fn host_probes_use_real_counters() {
    let dir = tempfile::tempdir().unwrap();
    let mut prev = collect::Counters::default();
    let (first, _) = collect::sample(dir.path(), 1800000000, &mut prev);
    assert!(first.values[CPU].is_none());
    assert!(first.disk.is_some() && first.memory.is_some());
    let mut ranking = collect::Ranking::default();
    assert!(ranking.get().rows.len() <= 5);
}

#[test]
#[ignore = "Replay 31 days of health storage and measure real chart responses"]
fn month_cost() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let mut db = history::Store::open(dir.path()).unwrap();
    let start = 1_800_000_000;
    let begin = Instant::now();
    for i in 0..=31 * 86400 / 5 {
        let mut s = reading(start + 5 * i, 0);
        s.values = [
            Some((i * 37 % 1001) as u32),
            Some((7000 + i % 1024) as u32),
            Some((15000 - i % 4000) as u32),
            Some(83),
            Some(0),
            Some((i % 8192) as u32),
            Some(20000),
            Some(234),
        ];
        db.record(
            &s,
            if i % 17280 == 0 {
                &[Kind::Started]
            } else {
                &[]
            },
            None,
        )
        .unwrap();
    }
    let bytes: u64 = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    println!(
        "31 days replayed in {:?}, {bytes} bytes including WAL",
        begin.elapsed()
    );
    assert!(bytes < 16 * 1024 * 1024);
    for (i, span) in RANGES.iter().enumerate() {
        use std::io::Write;
        let now = start + 31 * 86400;
        let t = Instant::now();
        let data = db.range(now, i).unwrap();
        let elapsed = t.elapsed();
        let json = serde_json::to_vec(&data).unwrap();
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(&json).unwrap();
        let size = enc.finish().unwrap().len();
        println!(
            "{span}s {} points, {elapsed:?}, {} bytes JSON, {size} gzip",
            data.points.len(),
            json.len()
        );
        assert!(data.points.len() <= 721 && data.points.len() >= 660);
        assert!(data.points.first().unwrap().0 >= now - *span as i64);
    }
}

#[test]
fn brief_stalls_and_repeated_throttle_events_do_not_flood_the_phone() {
    let mut state = incident::State::default();
    let mut all = vec![];
    for t in (0..=250).step_by(5) {
        let mut s = reading(t, 900);
        s.values[MEMORY] = Some(if t < 20 { 5 } else { 800 });
        let mut events = if t < 100 {
            vec![Kind::Throttle]
        } else {
            vec![]
        };
        state.observe(&s, &mut events);
        all.extend(events);
    }
    assert_eq!(
        all,
        vec![
            Kind::Throttle,
            Kind::Started,
            Kind::BuildPressure,
            Kind::BuildRecovered
        ]
    );
    assert!(state.active().is_empty());
}

#[test]
fn history_includes_unflushed_samples_and_does_not_bridge_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = history::Store::open(dir.path()).unwrap();
    let t = 1800000000;
    for dt in [0, 5, 20, 25] {
        db.record(&reading(t + dt, dt as u32), &[], None).unwrap();
    }
    let times: Vec<_> = db
        .range(t + 25, 0)
        .unwrap()
        .points
        .into_iter()
        .map(|p| p.0 - t)
        .collect();
    assert_eq!(times, [0, 5, 20, 25]);
}

#[test]
fn unavailable_history_preserves_live_warnings_and_never_follows_links() {
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("health.sqlite3");
    let other = dir.path().join("other");
    std::fs::write(&other, "untouched").unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let mut data = Data::default();
    for at in (100..=160).step_by(5) {
        let events = data.tick(dir.path(), reading(at, 0), vec![]).unwrap();
        if at == 160 {
            assert!(events.contains(&Kind::Disk));
        }
    }
    assert!(data.store.is_none());
    assert_eq!(std::fs::read_to_string(other).unwrap(), "untouched");
}

#[test]
#[ignore = "Measure native probe and recording cost without waiting between ticks"]
fn sampler_cost() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = Data::default();
    let mut prev = collect::Counters::default();
    let start = std::time::Instant::now();
    for i in 0..1000 {
        let (s, events) = collect::sample(dir.path(), 1_800_000_000 + i * 5, &mut prev);
        data.tick(dir.path(), s, events).unwrap();
    }
    assert!(data.store.is_some());
    eprintln!(
        "Mean elapsed time per sample including storage {:?}",
        start.elapsed() / 1000
    );
}

#[test]
fn health_history_accepts_symlinked_parent_but_rejects_linked_database() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    let alias = dir.path().join("var");
    symlink(&root, &alias).unwrap();
    let state = alias.join("collie");
    std::fs::create_dir(&state).unwrap();
    drop(history::Store::open(&state).unwrap());
    let db = root.join("collie/health.sqlite3");
    assert!(db.is_file());
    symlink(db, root.join("health.sqlite3")).unwrap();
    assert!(history::Store::open(&alias).is_err());
}
