//! Collect evidence without holding the database open across Rex and Git calls.
use super::{
    checkout::Checkout,
    inventory::{self, Address, Usage},
    open,
    process::Tree,
    wait,
};
use crate::{
    commands,
    projection::rows,
    review::registry::{self, LocalReview},
    rex,
    terminal::hooks,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Serialize)]
pub(super) struct Step {
    pub id: String,
    pub kind: &'static str,
    title: String,
    pub detail: String,
    pub reasons: Vec<String>,
    selected: bool,
    pub available: bool,
    pub confirmation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_folder: Option<PathBuf>,
}
impl Step {
    pub(super) fn new(
        id: impl Into<String>,
        kind: &'static str,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            title: title.into(),
            detail: detail.into(),
            reasons: vec![],
            selected: true,
            available: true,
            confirmation: false,
            worktree_folder: None,
        }
    }
    pub(super) fn assess(mut self, hard: &[String], unknown: &[String]) -> Self {
        self.available = hard.is_empty();
        self.confirmation = self.available && !unknown.is_empty();
        self.selected = self.available && !self.confirmation;
        self.reasons = hard.iter().chain(unknown).cloned().collect();
        self
    }
}
#[derive(Serialize, Default)]
pub(super) struct Preview {
    pub title: String,
    pub space: String,
    pub steps: Vec<Step>,
    pub panes: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Serialize, Default)]
pub(super) struct Plan {
    pub address: Address,
    pub owner: Option<String>,
    pub archived_at: Option<i64>,
    pub stamp: Option<String>,
    pub body: Preview,
    pub tree: Tree,
    pub checkouts: BTreeMap<String, Checkout>,
    pub reviews: BTreeMap<String, LocalReview>,
}

fn label<'a>(row: &'a Value, default: &'a str) -> &'a str {
    row["label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
}

impl Plan {
    fn archived(&self, db: &Connection) -> Result<Value> {
        let [session, block] = &self.address;
        rows(db,"SELECT * FROM agent_sessions WHERE id=? AND session=? AND block=? AND archived_at=? AND NOT background_viewer AND (ticket_at IS NULL OR ticket_at<=?)",
            params![self.owner,session,block,self.archived_at,jiff::Timestamp::now().as_second()-30])?.pop()
            .context("The archived conversation changed. Refresh Archive and try again.")
    }
    fn assignment(&self, db: &Connection) -> Result<Value> {
        Ok(rows(
            db,
            "SELECT agent,branch FROM task_worktree_assignments WHERE stamp=?",
            [&self.stamp],
        )?
        .pop()
        .unwrap_or_default())
    }
    pub fn check(&self, db: &Connection) -> Result<()> {
        if self.archived_at.is_some() {
            let row = self.archived(db)?;
            let assigned = self.assignment(db)?;
            ensure!(
                row["worktree_stamp"].as_str() == self.stamp.as_deref()
                    && assigned["agent"].as_str() == self.owner.as_deref()
                    && self.checkouts.values().any(|c| c.branch.is_some()
                        && c.branch.as_deref() == assigned["branch"].as_str()),
                "The worktree assignment changed. Check the current plan."
            );
        } else {
            let [session, primary] = &self.address;
            for pane in &self.body.panes {
                let expected = if pane == primary {
                    self.owner.as_deref()
                } else {
                    None
                };
                let owners = rows(
                    db,
                    "SELECT id,background_viewer FROM agent_sessions WHERE session=? AND block=? AND archived_at IS NULL",
                    [session, pane],
                )?;
                ensure!(
                    owners.len() <= 1
                        && owners.last().and_then(|r| r["id"].as_str()) == expected
                        && !owners.iter().any(|r| r["background_viewer"] == 1),
                    "A terminal's conversation changed. Refresh the cleanup preview."
                );
            }
        }
        Ok(())
    }
    pub fn resolve(root: &Path, data: &Value) -> Result<Self> {
        let agent = data
            .get("agent")
            .context("The selected conversation changed. Reopen the cleanup preview.")?;
        let owner = if agent.is_null() {
            None
        } else {
            Some(
                agent
                    .as_str()
                    .filter(|id| commands::valid(id))
                    .context("Choose a conversation.")?
                    .to_owned(),
            )
        };
        let archived_at = if data["archived_at"].is_null() {
            None
        } else {
            Some(
                data["archived_at"]
                    .as_i64()
                    .filter(|n| *n >= 0 && owner.is_some())
                    .context("Choose an exact archived conversation.")?,
            )
        };
        let mut plan = Self {
            address: [
                rex::target("session", data["session"].as_str())?,
                rex::target("block", data["block"].as_str())?,
            ],
            owner,
            archived_at,
            ..Self::default()
        };
        let [session, primary] = &plan.address;
        let mut db = open(root)?;
        let tx = db.transaction()?;
        let owners = rows(
            &tx,
            "SELECT id,block,provider,title,background_viewer FROM agent_sessions WHERE session=? AND archived_at IS NULL ORDER BY rowid",
            [session],
        )?;
        let owner = if archived_at.is_some() {
            let row = plan.archived(&tx)?;
            hooks::require_idle(&tx, plan.owner.as_deref().unwrap())?;
            plan.stamp = row["worktree_stamp"].as_str().map(String::from);
            row
        } else {
            let row = owners
                .iter()
                .rev()
                .find(|r| r["block"] == *primary)
                .cloned()
                .unwrap_or_default();
            ensure!(
                row["id"] == *agent,
                "The selected conversation changed. Reopen the cleanup preview."
            );
            ensure!(
                row["background_viewer"] != 1,
                "Use Close viewer for a Claude job that runs in the background."
            );
            row
        };
        let assignment = plan.assignment(&tx)?;
        let pulls=rows(&tx,"SELECT l.pr FROM review_links l JOIN agent_sessions a ON a.id=l.agent WHERE l.agent=? ORDER BY l.pr IS a.review_pr DESC,l.pr LIMIT 4",[&plan.owner])?.into_iter().filter_map(|r|r["pr"].as_str().map(String::from)).collect::<Vec<_>>();
        let waits = rows(
            &tx,
            "SELECT id,block,note FROM active_waits WHERE session=?",
            [session],
        )?;
        tx.commit()?;
        drop(db);
        let sessions = wait(inventory::sessions())?;
        let space = sessions.iter().find(|r| r["session_id"] == *session);
        plan.body.title = owner["title"].as_str().unwrap_or_default().to_owned();
        plan.body.space = space.map_or("Archive", |s| label(s, "Space")).to_owned();
        let mut found = BTreeMap::new();
        if archived_at.is_some() {
            ensure!(
                wait(rex::session_for(primary))?.is_none(),
                "Close the original Rex terminal before cleaning up its archived worktree."
            );
            match plan.recorded(&owner, &assignment, &pulls) {
                Ok(c) => {
                    found.insert(c.root.clone(), c);
                }
                Err(note) => plan.body.notes.push(note.into()),
            }
        } else {
            ensure!(space.is_some(), "This task is gone.");
            let directories = plan.live(&owners, &waits)?;
            for dir in directories {
                match wait(Checkout::inspect(&dir, &pulls, None)) {
                    Ok(Some(c)) => {
                        found.insert(c.root.clone(), c);
                    }
                    Ok(None) => (),
                    Err(_) => plan.body.notes.push(format!(
                        "Could not inspect the checkout for {}.",
                        dir.display()
                    )),
                }
            }
        }
        if !found.is_empty() {
            plan.add_checkouts(&sessions, found)?;
        }
        if archived_at.is_none() && plan.owner.is_some() {
            let provider = if owner["provider"] == "claude" {
                "Claude"
            } else {
                "Codex"
            };
            plan.body.steps.push(Step::new(
                "archive",
                "archive",
                "Archive this conversation",
                format!("Resume {provider} from Archive."),
            ));
        }
        Ok(plan)
    }
    fn recorded(
        &self,
        owner: &Value,
        assigned: &Value,
        pulls: &[String],
    ) -> Result<Checkout, &'static str> {
        let root = Path::new(owner["checkout_root"].as_str().unwrap_or_default());
        if !root.is_absolute() || self.stamp.is_none() || owner["main_checkout"].is_null() {
            return Err(
                "Collie Server has no verified linked worktree for this archived conversation.",
            );
        }
        if !root.is_dir() {
            return Err("The recorded worktree is no longer at this folder.");
        }
        if !assigned.is_null() && assigned["agent"] != owner["id"] {
            return Err(
                "Collie Server recorded that another conversation used this checkout later. Its folder and reviews will stay.",
            );
        }
        if assigned["branch"].as_str().is_none_or(str::is_empty) {
            return Err(
                "Collie Server could not verify the branch assigned to this conversation. Its folder and reviews will stay.",
            );
        }
        let stale = "Collie Server could not verify the recorded worktree identity. Its folder and reviews will stay.";
        let checkout = wait(Checkout::inspect(root, pulls, None))
            .ok()
            .flatten()
            .ok_or(stale)?;
        let [dev, ino] = checkout.identity[2];
        if checkout.root != root
            || checkout.main.as_deref().and_then(Path::to_str) != owner["main_checkout"].as_str()
            || !owner["checkout_identity"]
                .as_str()
                .is_some_and(|saved| crate::git::same_files(saved, &format!("{dev}:{ino}")))
            || !crate::git::same_stamp(self.stamp.as_deref(), checkout.stamp().as_deref())
        {
            return Err(stale);
        }
        if checkout.branch.as_deref() != assigned["branch"].as_str() {
            return Err(
                "The worktree branch changed after this conversation used it. Its folder and reviews will stay.",
            );
        }
        Ok(checkout)
    }

    fn addresses(&self) -> Vec<Address> {
        self.body
            .panes
            .iter()
            .map(|p| [self.address[0].clone(), p.clone()])
            .collect()
    }

    fn live(&mut self, owners: &[Value], waits: &[Value]) -> Result<BTreeSet<PathBuf>> {
        let [session, primary] = &self.address;
        let blocks = wait(inventory::terminals(session))?;
        let selected = blocks
            .iter()
            .find(|b| b["block_id"] == *primary)
            .context("This terminal is gone.")?;
        if self.owner.is_none() {
            self.body.title = label(selected, "Terminal").to_owned();
        }
        let peers = blocks.iter().filter(|b| {
            selected["window_id"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
                && b["window_id"] == selected["window_id"]
                && b["block_id"] != *primary
                && !owners.iter().any(|r| r["block"] == b["block_id"])
        });
        let mut labels = vec![];
        for pane in std::iter::once(selected).chain(peers) {
            let id = rex::target("block", pane["block_id"].as_str())?;
            if let Some(note) = waits.iter().find(|r| r["block"] == id) {
                self.body.steps.push(Step::new(
                    format!("wait/{}", note["id"].as_str().context("Invalid wait.")?),
                    "wait",
                    "Clear waiting note",
                    note["note"].as_str().unwrap_or_default(),
                ));
            }
            self.body.panes.push(id);
            labels.push(label(pane, "Terminal").to_owned());
        }
        let terms = wait(inventory::processes(self.addresses()))?;
        self.tree = Tree::inspect(terms.values().flat_map(|t| t.pids.iter().copied()))?;
        let n = labels.len();
        let mut title = format!("Stop {n} terminal{}", if n == 1 { "" } else { "s" });
        let count = self.tree.detached.len();
        if count > 0 {
            title += &format!(
                " and {count} detached process{}",
                if count == 1 { "" } else { "es" }
            );
            labels.extend(self.tree.detached.iter().map(|p| p.name.clone()));
        }
        self.body
            .steps
            .push(Step::new("stop", "stop", title, labels.join(" · ")));
        if terms.values().any(|t| !t.ended && t.paths.is_empty()) {
            self.body.notes.push(
                "Rex could only verify some terminal folders. The other checkouts will be kept."
                    .into(),
            );
        }
        Ok(terms
            .values()
            .filter_map(|t| t.paths.first().filter(|p| p.is_dir()).cloned())
            .collect())
    }

    fn add_checkouts(
        &mut self,
        sessions: &[Value],
        found: BTreeMap<PathBuf, Checkout>,
    ) -> Result<()> {
        let usage = wait(Usage::inspect(sessions, &self.addresses()));
        let entries = wait(registry::active());
        if entries.is_err() {
            self.body
                .notes
                .push("The local tuicr review registry could not be read.".into());
        }
        for (root, checkout) in found {
            let mut hard = checkout.reasons.clone();
            let unknown = usage.reasons(&root, &self.tree, &mut hard)?;
            if entries.is_err() {
                hard.push("Collie Server could not verify the local tuicr reviews.".into());
            }
            let mut unrelated = false;
            for review in entries.iter().flatten().filter(|r| r.root == root) {
                if self.archived_at.is_some()
                    && Some(review.branch.trim_start_matches("refs/heads/"))
                        != checkout.branch.as_deref()
                {
                    unrelated = true;
                    continue;
                }
                let id = format!("review/{}", review.slug);
                self.body.steps.push(
                    Step::new(&id, "review", "Remove local tuicr review", &review.title)
                        .assess(&hard, &unknown),
                );
                ensure!(
                    self.reviews.insert(id, review.clone()).is_none(),
                    "Duplicate local review."
                );
            }
            if unrelated {
                hard.push(
                    "A local tuicr review at this checkout belongs to a different branch.".into(),
                );
            }
            let mut detail = checkout.branch.as_ref().map_or_else(
                || "Branches are kept.".to_owned(),
                |b| format!("Branch {b} will be kept."),
            );
            if let Some(pull) = &checkout.merged {
                detail = format!("GitHub merged {}. {detail}", pull.key);
            }
            let digest = format!("{:x}", Sha256::digest(root.as_os_str().as_encoded_bytes()));
            let id = format!("worktree/{}", &digest[..32]);
            let mut step = Step::new(
                &id,
                "worktree",
                format!("Remove {}", root.display()),
                detail,
            )
            .assess(&hard, &unknown);
            step.worktree_folder = Some(root);
            self.body.steps.push(step);
            self.checkouts.insert(id, checkout);
        }
        Ok(())
    }
}
