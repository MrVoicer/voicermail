//! Enumeration and reconciliation of one IMAP folder: its UIDVALIDITY, every
//! UID it holds (read in bounded windows, each committed with the scan that
//! observed it) and, only after a complete pass, removal of what it no longer
//! holds. A pass that stops part way deletes nothing.
use super::{Account, Inner, Result, scheduler::Stop};
use crate::cache::offline::Entry;
use crate::providers::imap::offline::{Folder, Session, WINDOW};
use std::sync::Arc;

pub(super) enum Pass {
    Complete,
    Interrupted,
}

pub(super) async fn folder(
    inner: &Arc<Inner>,
    account: &Arc<Account>,
    stop: &Arc<Stop>,
    session: &mut Session,
    folder: &Folder,
    interrupted: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Pass> {
    let opened = stop.guard(session.open_folder(&folder.name)).await??;
    let name = folder.name.clone();
    let known = {
        let name = name.clone();
        inner
            .with_store(account, Some(stop.clone()), move |store| {
                Ok(store
                    .mailboxes()?
                    .into_iter()
                    .find(|m| m.name == name)
                    .and_then(|m| m.validity))
            })
            .await?
    };
    if known != Some(opened.validity) {
        // A new generation: nothing recorded under the old one names a
        // message the folder still holds.
        let name = name.clone();
        let validity = opened.validity;
        inner
            .with_store(account, Some(stop.clone()), move |store| match known {
                Some(_) => store.reset_mailbox(&name, validity),
                None => store.set_validity(&name, validity),
            })
            .await?;
    }
    let scan = {
        let name = name.clone();
        inner
            .with_store(account, Some(stop.clone()), move |store| {
                store.begin_scan(&name)
            })
            .await?
    };
    let uids = stop.guard(session.uids()).await??;
    for window in uids.chunks(WINDOW) {
        if interrupted() {
            return Ok(Pass::Interrupted);
        }
        let seen = stop
            .guard(session.window(&name, opened.validity, window))
            .await??;
        let entries: Vec<Entry> = seen
            .into_iter()
            .map(|s| Entry {
                id: s.id,
                uid: s.uid,
                date: s.date,
                size: s.size,
                labels: s.labels,
            })
            .collect();
        let name = name.clone();
        inner
            .with_store(account, Some(stop.clone()), move |store| {
                store.record(&name, scan, &entries)
            })
            .await?;
        inner.emit(account, false);
    }
    let uid_next = opened.uid_next;
    inner
        .with_store(account, Some(stop.clone()), move |store| {
            store.finish_scan(&name, scan, uid_next).map(drop)
        })
        .await?;
    Ok(Pass::Complete)
}
