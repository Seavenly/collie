use super::*;
pub(super) fn fill(h: &mut View) {
    let at = crate::ui::unix_time() as i64;
    let mut sample = Sample {
        at,
        memory: Some(18432),
        disk: Some(98304),
        limit: Some(8192),
        high: Some(6144),
        reserve: Some(10240),
        uptime: Some(172292),
        ..Default::default()
    };
    let step = STEPS[h.range] as i64;
    let start = at - RANGES[h.range] as i64;
    let mut history = History::default();
    for i in 0..=RANGES[h.range] / STEPS[h.range] {
        let t = (start / step + i as i64) * step;
        if (180..210).contains(&i) {
            continue;
        }
        let x = i as f32;
        let burst = ((x * 0.023).sin() * 0.5 + 0.5).powi(4);
        let wave = (x * 0.11).sin() * 0.5 + 0.5;
        let v = [
            (90. + burst * 650. + wave * 150.) as u32,
            (9400. - burst * 2300. - wave * 320.) as u32,
            18432 - i * 6,
            190,
            0,
            (2300. + burst * 4400. + wave * 310.) as u32,
            0,
            120,
        ];
        sample.values = v.map(Some);
        sample.values[CACHE] = None;
        history.points.push(Point(
            t,
            sample
                .values
                .map(|v| v.map(|x| [x - x / 40, x, x + x / 40])),
        ));
    }
    history.events.push(Event {
        kind: Kind::Upgrade,
        at: start + RANGES[h.range] as i64 / 3,
    });
    let processes = h.processes.then(|| Processes {
        rows: vec![Process {
            name: "rustc".into(),
            cpu: Some(1240),
            mib: 1134,
        }],
        partial: false,
    });
    h.history = Some(history);
    h.snapshot = Some(Snapshot {
        sample,
        processes,
        recording: true,
        ..Default::default()
    });
}
