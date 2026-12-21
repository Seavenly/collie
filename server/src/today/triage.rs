//! Freeze at most seven ranked inbox tasks per day. A user decision owns
//! its slot through midnight, but an external removal releases the slot.
//! The thresholds are personal policy, read from `today.json`.
use crate::{
    host,
    notes::inbox::{Task, Tasks},
    projection::rows,
};
use anyhow::{Context, Result, ensure};
use jiff::civil::Date;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashSet;

fn age(days: i64) -> String {
    if days < 14 {
        format!("{days}d")
    } else if days < 60 {
        format!("{}w", (days as f64 / 7.).round_ties_even())
    } else {
        format!("{}mo", (days as f64 / 30.).round_ties_even())
    }
}

/// When an item earns a Triage slot. Days are whole local days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    /// Slots frozen per day.
    pub slots: usize,
    /// A due date this many days ahead or fewer counts as due.
    pub due_ahead: i64,
    /// Overdue items stop counting as due after this many days.
    pub overdue: i64,
    /// Items raised this many days ago or fewer count as new.
    pub new: i64,
    /// A #waiting item with no update for this many days needs a nudge.
    pub waiting: i64,
    /// A #mine item with no update for this many days is stale.
    pub stale: i64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            slots: 7,
            due_ahead: 2,
            overdue: 14,
            new: 3,
            waiting: 5,
            stale: 14,
        }
    }
}

impl Policy {
    /// Read the optional `triage` object from `today.json`. Unknown keys and
    /// values out of range are errors, so a typo never silently changes Today.
    pub fn read(options: &Value) -> Result<Self> {
        let mut policy = Self::default();
        let Some(map) = options.get("triage").filter(|v| !v.is_null()) else {
            return Ok(policy);
        };
        let map = map
            .as_object()
            .context("Set triage in today.json to an object.")?;
        for (key, value) in map {
            let n = value
                .as_u64()
                .with_context(|| format!("Set triage.{key} in today.json to a whole number."))?;
            let (field, range): (&mut i64, std::ops::RangeInclusive<u64>) = match key.as_str() {
                "slots" => {
                    ensure!(
                        (1..=20).contains(&n),
                        "Set triage.slots in today.json from 1 to 20."
                    );
                    policy.slots = n as usize;
                    continue;
                }
                "due_ahead_days" => (&mut policy.due_ahead, 0..=60),
                "overdue_days" => (&mut policy.overdue, 0..=365),
                "new_days" => (&mut policy.new, 0..=60),
                "waiting_days" => (&mut policy.waiting, 1..=365),
                "stale_days" => (&mut policy.stale, 1..=365),
                _ => anyhow::bail!("today.json has an unknown triage setting: {key}."),
            };
            ensure!(
                range.contains(&n),
                "Set triage.{key} in today.json from {} to {}.",
                range.start(),
                range.end()
            );
            *field = n as i64;
        }
        Ok(policy)
    }
}

impl Task {
    fn rank(&self, today: Date, policy: &Policy) -> Option<(usize, i64, String)> {
        if self.tag == "fyi" {
            return None;
        }
        if let Some(due) = self.due {
            let delta = today.duration_until(due).as_secs() / 86400;
            if (-policy.overdue..=policy.due_ahead).contains(&delta) {
                let label = match delta {
                    0 => "Due today".to_owned(),
                    1 => "Due tomorrow".to_owned(),
                    2..=6 => format!("Due {}", due.strftime("%a")),
                    7.. => format!("Due {}", due.strftime("%b %-d")),
                    _ => format!("Overdue {}d", -delta),
                };
                return Some((0, delta, label));
            }
        }
        let elapsed = |date: Date| date.duration_until(today).as_secs() / 86400;
        let days = self.raised.map_or(999, elapsed);
        if (0..=policy.new).contains(&days) && self.due.is_none_or(|d| d <= today) {
            return Some((1, days, "New".into()));
        }
        let recent = self
            .updates
            .iter()
            .filter_map(|(date, _)| date.parse::<Date>().ok())
            .chain(self.raised)
            .max();
        let quiet = recent.map_or(999, elapsed);
        match self.tag.as_str() {
            "waiting" if quiet >= policy.waiting => {
                Some((2, -quiet, format!("No update {}", age(quiet))))
            }
            "mine" if quiet >= policy.stale => Some((3, -quiet, format!("Stale {}", age(quiet)))),
            _ => None,
        }
    }

    fn view(&self, reason: &str) -> Value {
        let updates = self.updates[self.updates.len().saturating_sub(20)..]
            .iter()
            .map(|(date, text)| json!({"date":date,"text":text}))
            .collect::<Vec<_>>();
        json!({"id":self.id,"title":self.title,"tag":self.tag,"text":self.body,"reason":reason,
            "line":self.line,"source":self.source,"updates":updates,
            "raised":self.raised.map(|d|d.to_string()),"due":self.due.map(|d|d.to_string())})
    }
}

fn pick<'a>(
    items: impl Iterator<Item = &'a Task>,
    today: Date,
    policy: &Policy,
    mut cap: usize,
) -> Vec<String> {
    if cap == 0 {
        return Vec::new();
    }
    let mut groups = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for item in items {
        if let Some((index, score, _)) = item.rank(today, policy) {
            groups[index].push((score, item.line, &item.id));
        }
    }
    for group in &mut groups {
        group.sort_unstable();
    }
    let mut take = [0; 4];
    // Give each stale group one place before filling due and new work.
    for i in [2, 3, 0, 1] {
        take[i] = groups[i].len().min(cap).min(if i >= 2 { 1 } else { cap });
        cap -= take[i];
    }
    let spare = cap;
    for (i, limit) in [
        (2, spare.div_ceil(2)),
        (3, spare / 2),
        (2, spare),
        (3, spare),
    ] {
        let extra = (groups[i].len() - take[i]).min(limit).min(cap);
        take[i] += extra;
        cap -= extra;
    }
    groups
        .into_iter()
        .zip(take)
        .flat_map(|(group, n)| group.into_iter().take(n).map(|(_, _, id)| id.clone()))
        .collect()
}

pub(super) struct Day<'a> {
    pub scope: &'a str,
    pub today: Date,
    pub now: i64,
    pub inbox: &'a Tasks,
    pub brief: &'a [Value],
    pub issue: Option<&'a str>,
    pub hold: bool,
    pub branch: Option<&'a super::checkout::Branch>,
    pub pending: Option<&'a Value>,
    pub policy: Policy,
}

impl Day<'_> {
    pub fn project(&self, db: &Connection) -> Result<Value> {
        let day = self.today.to_string();
        let scope = self.branch.map_or(self.scope, |b| b.scope.as_str());
        let stored = db
            .query_row(
                "SELECT slots,cap FROM today_days WHERE root=? AND day=?",
                params![scope, day],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, usize>(1)?)),
            )
            .optional()?;
        let mut actions = rows(
            db,
            "SELECT a.*,e.oid,e.edit FROM today_actions a LEFT JOIN today_note_edits e
             ON e.root=a.root AND e.token=a.token WHERE a.day=? AND
             (a.root=? OR (a.root=? AND (e.oid IS NULL OR json_extract(e.edit,'$.branch')=?)))
             ORDER BY a.at DESC,a.rowid DESC",
            params![day, scope, self.scope, self.branch.map(|b| &b.name)],
        )?;
        let mut seen = HashSet::new();
        actions.retain(|a| seen.insert(a["item"].clone()));
        let handled: HashSet<_> = actions.iter().filter_map(|a| a["item"].as_str()).collect();
        let mut until = std::collections::HashMap::<String, String>::new();
        for row in db
            .prepare("SELECT item,snooze FROM today_actions WHERE root=? AND day<=? AND snooze>?")?
            .query_map(params![self.scope, day, day], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
        {
            let (item, date) = row?;
            let latest = until.entry(item).or_default();
            if date > *latest {
                *latest = date;
            }
        }
        let mut snoozed: HashSet<String> = until.keys().cloned().collect();
        for action in &actions {
            if action["action"] == "keep"
                && let Some(edit) = action["edit"].as_str()
            {
                let edit: Value = serde_json::from_str(edit)?;
                if let Some(key) = edit["kept"].as_str() {
                    snoozed.insert(key.to_owned());
                }
            }
        }
        if let Some(pending) = self.pending
            && pending["action"] == "keep"
            && let Some(key) = pending["edit"]["kept"].as_str()
        {
            snoozed.insert(key.to_string());
        }
        let available = |id: &str| !handled.contains(id) && !snoozed.contains(id);
        let mut fyi = Vec::new();
        let mut actionable = Vec::new();
        for item in self.inbox.values().filter(|t| available(&t.id)) {
            if item.tag == "fyi" {
                fyi.push(item);
            } else {
                actionable.push(item);
            }
        }
        let (mut slots, cap) = match stored.as_ref() {
            Some((json, cap)) => (serde_json::from_str::<Vec<String>>(json)?, *cap),
            None => (
                actions
                    .iter()
                    .filter(|a| !self.brief.iter().any(|b| b["id"] == a["item"]))
                    .filter_map(|a| a["item"].as_str().map(str::to_owned))
                    .collect(),
                self.policy.slots,
            ),
        };
        if self.issue.is_none() && self.pending.is_none() {
            let previous = slots.clone();
            slots.retain(|key| {
                !available(key) || self.inbox.get(key).is_some_and(|i| i.tag != "fyi")
            });
            let add = pick(
                actionable
                    .iter()
                    .copied()
                    .filter(|i| !slots.contains(&i.id)),
                self.today,
                &self.policy,
                cap.saturating_sub(slots.len()),
            );
            slots.extend(add);
            if !(self.hold && stored.is_none())
                && (stored.is_none() || slots != previous || slots.len() != cap)
            {
                db.execute(
                    "INSERT INTO today_days(root,day,slots,cap) VALUES(?,?,?,?)
                    ON CONFLICT(root,day) DO UPDATE SET slots=excluded.slots,cap=excluded.cap",
                    params![scope, day, serde_json::to_string(&slots)?, slots.len()],
                )?;
            }
        }
        let items: Vec<_> = slots
            .iter()
            .filter_map(|id| self.inbox.get(id))
            .filter(|i| available(&i.id) && i.tag != "fyi")
            .map(|i| {
                i.view(
                    &i.rank(self.today, &self.policy)
                        .map_or_else(|| "Today".into(), |r| r.2),
                )
            })
            .collect();
        // Every open line, in file order, for the full inbox view.
        let mut open: Vec<_> = self.inbox.values().collect();
        open.sort_unstable_by_key(|t| t.line);
        let inbox: Vec<_> = open
            .into_iter()
            .map(|t| {
                let reason = t.rank(self.today, &self.policy).map(|r| r.2);
                let mut view = t.view(reason.as_deref().unwrap_or_default());
                // A snooze made today is also among today's handled actions.
                let state = if snoozed.contains(&t.id) {
                    "snoozed"
                } else if handled.contains(t.id.as_str()) {
                    "handled"
                } else if t.tag != "fyi" && slots.contains(&t.id) {
                    "today"
                } else {
                    "open"
                };
                view["state"] = state.into();
                view["snooze_until"] = until.get(&t.id).cloned().into();
                view
            })
            .collect();
        let brief: Vec<_> = self
            .brief
            .iter()
            .filter(|b| b["id"].as_str().is_some_and(available))
            .collect();
        fyi.sort_unstable_by_key(|item| std::cmp::Reverse((item.raised, item.line)));
        let skim: Vec<_> = fyi.iter().take(10).map(|i| i.view("")).collect();
        let history:Vec<_>=actions.iter().take(20).map(|a|{
            let valid=a["at"].as_i64().is_some_and(|at|(self.now-600..=self.now).contains(&at));
            json!({"item":a["item"],"title":a["title"],"action":a["action"],"snooze_until":a["snooze"],"undo_token":valid.then_some(&a["token"]),"commit":a["oid"],"state_scope":a["root"]})
        }).collect();
        let undo = history
            .iter()
            .find(|e| !e["undo_token"].is_null())
            .map(|e| json!({"token":e["undo_token"],"title":e["title"]}));
        Ok(
            json!({"items":items,"brief":brief,"skim":skim,"inbox":inbox,"fyi":fyi.len(),"more":actionable.len().saturating_sub(items.len()),
            "handled":actions.len(),"had_items":!slots.is_empty()||!self.brief.is_empty()||!actions.is_empty(),
            "issue":self.issue,"undo":undo,"history":history}),
        )
    }

    pub fn decide(
        &self,
        db: &Connection,
        triage: &Value,
        action: &Value,
    ) -> Result<Option<String>> {
        let day = self.today.to_string();
        let kind = action["action"].as_str().unwrap_or_default();
        if kind == "undo" {
            let entry = triage["history"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| !a["undo_token"].is_null() && a["undo_token"] == action["item"])
                .context("That decision can no longer be undone.")?;
            ensure!(
                entry["commit"].is_null(),
                "Inbox commits are disabled on the Rex host."
            );
            db.execute(
                "DELETE FROM today_actions WHERE root=? AND day=? AND token=?",
                params![self.scope, day, entry["undo_token"].as_str()],
            )?;
            return Ok(entry["item"].as_str().map(str::to_owned));
        }
        let days = match kind {
            "done" => None,
            "tomorrow" => Some(1),
            "week" => Some(8 - self.today.weekday().to_monday_one_offset()),
            "done_git" | "drop_git" | "keep" => {
                anyhow::bail!("Inbox commits are disabled on the Rex host.")
            }
            _ => anyhow::bail!("Choose done, tomorrow, or next week."),
        };
        let item = ["items", "brief", "skim", "inbox"]
            .iter()
            .flat_map(|key| triage[*key].as_array().unwrap())
            .find(|item| item["id"] == action["item"])
            .context("That item is no longer in today's triage list.")?;
        let until = days
            .map(|n| self.today.checked_add(jiff::Span::new().days(n)))
            .transpose()?
            .map(|d| d.to_string());
        db.execute("INSERT INTO today_actions(root,day,item,action,title,snooze,token,at) VALUES(?,?,?,?,?,?,?,?)",
            params![self.scope,day,item["id"].as_str(),kind,item["title"].as_str(),until,host::random_hex::<16>()?,self.now])?;
        Ok(None)
    }

    pub fn publish(&self, db: &Connection, triage: &Value) -> Result<()> {
        let counts = if self.issue.is_some() {
            [0; 4]
        } else {
            let brief = triage["brief"].as_array().unwrap().len();
            let fyi = self.inbox.values().filter(|t| t.tag == "fyi").count();
            [
                triage["items"].as_array().unwrap().len() + brief,
                brief,
                self.inbox.len() - fyi,
                fyi,
            ]
        };
        store(
            db,
            self.today,
            Some(self.scope),
            counts,
            self.issue,
            self.now,
        )
    }
}

pub(super) fn store(
    db: &Connection,
    day: Date,
    scope: Option<&str>,
    counts: [usize; 4],
    issue: Option<&str>,
    now: i64,
) -> Result<()> {
    db.execute("INSERT INTO today_counts(id,day,scope,slice,brief,opened,fyi,error,updated_at) VALUES(1,?,?,?,?,?,?,?,?)
        ON CONFLICT(id) DO UPDATE SET day=excluded.day,scope=excluded.scope,slice=excluded.slice,
        brief=excluded.brief,opened=excluded.opened,fyi=excluded.fyi,error=excluded.error,updated_at=excluded.updated_at
        WHERE (day,scope,slice,brief,opened,fyi,error) IS NOT
        (excluded.day,excluded.scope,excluded.slice,excluded.brief,excluded.opened,excluded.fyi,excluded.error)",
        params![day.to_string(),scope,counts[0],counts[1],counts[2],counts[3],issue,now])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::inbox;

    #[test]
    fn hold_defers_freezing_until_ingestion_and_slots_reset_at_midnight() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        let mut body = "## Open\n- [ ] 2026-11-24 #mine First\n".to_owned();
        let first = inbox::parse(&body);
        let mut day = Day {
            scope: "notes",
            today: "2026-11-24".parse()?,
            now: 1000,
            inbox: &first,
            brief: &[],
            issue: None,
            hold: true,
            branch: None,
            pending: None,
            policy: Policy::default(),
        };
        assert_eq!(day.project(&db)?["items"].as_array().unwrap().len(), 1);
        body.push_str("- [ ] 2026-11-10 #waiting Ask ops\n");
        let second = inbox::parse(&body);
        day.inbox = &second;
        day.hold = false;
        let frozen = day.project(&db)?;
        assert_eq!(frozen["items"][1]["reason"], "No update 2w");
        body.push_str("- [ ] 2026-11-24 #mine Later\n");
        let third = inbox::parse(&body);
        day.inbox = &third;
        assert_eq!(day.project(&db)?["more"], 1);
        day.today = day.today.tomorrow()?;
        assert_eq!(day.project(&db)?["items"].as_array().unwrap().len(), 3);
        Ok(())
    }

    #[test]
    fn undo_is_scoped_single_use_and_expires_in_ten_minutes() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        let empty = Tasks::new();
        let day = Day {
            scope: "notes",
            today: "2026-11-23".parse()?,
            now: 1000,
            inbox: &empty,
            brief: &[],
            issue: None,
            hold: false,
            branch: None,
            pending: None,
            policy: Policy::default(),
        };
        for n in 0..22 {
            db.execute(
                "INSERT INTO today_actions(root,day,item,action,title,token,at)
                VALUES(?, '2026-11-23', ?, 'done', 'Task', ?, ?)",
                params![
                    if n == 21 { "other" } else { "notes" },
                    format!("item-{n}"),
                    format!("token-{n}"),
                    if n < 2 { 399 } else { 1000 - n }
                ],
            )?;
        }
        let view = day.project(&db)?;
        assert_eq!(view["handled"], 21);
        assert_eq!(view["history"].as_array().unwrap().len(), 20);
        assert_eq!(view["history"][19]["item"], "item-1");
        assert!(view["history"][19]["undo_token"].is_null());
        let undo = |token: &str| {
            day.decide(
                &db,
                &day.project(&db)?,
                &json!({"action":"undo","item":token}),
            )
        };
        assert_eq!(undo("token-3")?.as_deref(), Some("item-3"));
        for token in ["token-1", "token-3", "token-21"] {
            assert!(undo(token).is_err());
        }
        assert_eq!(day.project(&db)?["handled"], 20);
        Ok(())
    }

    #[test]
    fn policy_reads_known_settings_and_rejects_typos() -> Result<()> {
        assert_eq!(Policy::read(&json!({}))?, Policy::default());
        let policy = Policy::read(&json!({"triage":{"slots":5,"stale_days":30,"waiting_days":7}}))?;
        assert_eq!(
            (policy.slots, policy.stale, policy.waiting, policy.new),
            (5, 30, 7, 3)
        );
        for bad in [
            json!({"triage":{"stale":30}}),
            json!({"triage":{"slots":0}}),
            json!({"triage":{"new_days":-1}}),
            json!({"triage":[]}),
        ] {
            assert!(Policy::read(&bad).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn inbox_lists_every_open_item_with_its_state() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../schema.sql"))?;
        let body = "## Open\n- [ ] 2026-10-01 #mine Renew the staging certificate ^aa11bb\n\
            - [ ] 2026-10-02 #mine Clean up old dashboards ^bb22cc\n\
            - [ ] 2026-10-03 #mine Archive the test bucket ^cc33dd\n\
            - [ ] 2026-11-20 #fyi Watch the release train ^dd44ee\n";
        let tasks = inbox::parse(body);
        let day = Day {
            scope: "notes",
            today: "2026-11-24".parse()?,
            now: 1000,
            inbox: &tasks,
            brief: &[],
            issue: None,
            hold: false,
            branch: None,
            pending: None,
            policy: Policy {
                slots: 1,
                ..Policy::default()
            },
        };
        let view = day.project(&db)?;
        let states = |v: &Value| {
            v["inbox"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    (
                        i["title"].as_str().unwrap().to_owned(),
                        i["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(view["items"].as_array().unwrap().len(), 1);
        assert_eq!(view["inbox"][0]["reason"], "Stale 8w");
        let first = view["items"][0]["id"].clone();
        let slotted = states(&view)
            .into_iter()
            .filter(|(_, s)| s == "today")
            .count();
        assert_eq!(slotted, 1);
        // An item outside today's slots can still be snoozed from the inbox view.
        let other = view["inbox"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] != first && i["tag"] == "mine")
            .unwrap()["id"]
            .clone();
        day.decide(&db, &view, &json!({"action":"tomorrow","item":other}))?;
        day.decide(&db, &view, &json!({"action":"done","item":first}))?;
        let view = day.project(&db)?;
        let by_id = |id: &Value| {
            view["inbox"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| &i["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(by_id(&first)["state"], "handled");
        assert_eq!(by_id(&other)["state"], "snoozed");
        assert_eq!(by_id(&other)["snooze_until"], "2026-11-25");
        assert_eq!(view["inbox"][3]["state"], "open");
        assert_eq!(view["inbox"][3]["tag"], "fyi");
        Ok(())
    }
}
