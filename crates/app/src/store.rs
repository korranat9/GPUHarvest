use crate::simulator::Simulator;
use anyhow::{Context, Result, ensure};
use gpuharvest_core::{Event, Snapshot};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;
use tokio::sync::{mpsc, oneshot};

struct Message {
    event: Option<Event>,
    preview: bool,
    reply: oneshot::Sender<Result<Snapshot>>,
}

#[derive(Clone)]
pub struct Store(mpsc::Sender<Message>);

impl Store {
    pub async fn open(path: &Path, read_only: bool) -> Result<Self> {
        let ephemeral = read_only && !path.try_exists()?;
        let mut db = if ephemeral {
            SqliteConnection::connect("sqlite::memory:").await?
        } else {
            SqliteConnection::connect_with(
                &SqliteConnectOptions::new()
                    .filename(path)
                    .read_only(read_only)
                    .create_if_missing(!read_only),
            )
            .await?
        };
        if !read_only || ephemeral {
            sqlx::migrate!().run(&mut db).await?;
        }
        let (tx, mut rx) = mpsc::channel::<Message>(32);
        tokio::spawn(async move {
            while let Some(message) = rx.recv().await {
                let result = transition(&mut db, message.event, message.preview || read_only).await;
                let _ = message.reply.send(result);
            }
        });
        Ok(Self(tx))
    }

    pub async fn run(&self, event: Option<Event>, preview: bool) -> Result<Snapshot> {
        let (reply, rx) = oneshot::channel();
        self.0
            .send(Message {
                event,
                preview,
                reply,
            })
            .await
            .context("scheduler offline")?;
        rx.await.context("scheduler dropped response")?
    }
}

async fn transition(
    db: &mut SqliteConnection,
    event: Option<Event>,
    preview: bool,
) -> Result<Snapshot> {
    // Serialize writers across CLI processes as well as tasks. Replay under the same lock
    // so a stale snapshot cannot overwrite an intervening release or renewal.
    let write = event.is_some() && !preview;
    let mut tx = db
        .begin_with(if write { "BEGIN IMMEDIATE" } else { "BEGIN" })
        .await?;
    let rows = sqlx::query_as::<_, (i64, String)>(
        "SELECT revision, event_json FROM events ORDER BY revision",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut state = Snapshot::new(&Simulator);
    for (revision, json) in rows {
        let event: Event = serde_json::from_str(&json).context("invalid journal event")?;
        state = state
            .plan(&event, &Simulator)
            .context("journal replay failed")?;
        ensure!(
            i64::try_from(state.revision)? == revision,
            "journal revision mismatch"
        );
    }
    if let Some(event) = event {
        let proposal = state.plan(&event, &Simulator)?;
        if write && proposal.revision != state.revision {
            sqlx::query("INSERT INTO events(revision, event_json) VALUES (?, ?)")
                .bind(i64::try_from(proposal.revision)?)
                .bind(serde_json::to_string(&event)?)
                .execute(&mut *tx)
                .await?;
        }
        state = proposal;
    }
    tx.commit().await?;
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpuharvest_core::{Profile, Request, Status};

    fn request(id: &str) -> Event {
        Event::Request {
            request: Request {
                id: id.into(),
                profile: Profile::Game,
                gpus: vec!["sim-0".into(), "sim-1".into()],
                memory_mib: 1024,
                ttl_s: 15,
            },
        }
    }

    #[tokio::test]
    async fn two_writers_cannot_grant_the_same_group() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let first = Store::open(&path, false).await?;
        let second = Store::open(&path, false).await?;
        let (a, b) = tokio::join!(
            first.run(Some(request("one")), false),
            second.run(Some(request("two")), false)
        );
        a?;
        b?;
        let state = first.run(None, true).await?;
        assert_eq!(state.revision, 2);
        assert_eq!(
            state.leases.values().filter(|l| l.holds_devices()).count(),
            1
        );
        Ok(())
    }

    #[tokio::test]
    async fn restart_fences_old_grants_preserves_pause_and_rejects_stale_completions() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let store = Store::open(&path, false).await?;
        store.run(Some(request("one")), false).await?;
        store
            .run(Some(Event::Pause { paused: true }), false)
            .await?;
        drop(store);
        let store = Store::open(&path, false).await?;
        let state = store.run(Some(Event::Restart), false).await?;
        assert!(state.paused);
        assert_eq!(state.leases["one"].status, Status::Verifying);
        assert!(
            store
                .run(
                    Some(Event::Verify {
                        id: "one".into(),
                        generation: 1
                    }),
                    false
                )
                .await
                .is_err()
        );
        let next = store.run(Some(request("two")), false).await?;
        assert_eq!(next.leases["two"].status, Status::Pending);
        assert_eq!(next.revision, 4);
        Ok(())
    }

    #[tokio::test]
    async fn preview_is_read_only_even_before_initialization() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("state.db");
        let store = Store::open(&path, true).await?;
        assert_eq!(store.run(Some(request("job")), true).await?.revision, 1);
        assert!(!path.exists());
        let store = Store::open(&path, false).await?;
        store.run(Some(request("job")), true).await?;
        assert_eq!(store.run(None, true).await?.revision, 0);
        Ok(())
    }
}
