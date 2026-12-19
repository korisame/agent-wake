//! A desktop browser tab is a sibling of the chat UI in the app shell.
//! Its host and two wrapper groups survive a full document navigation.
//! The position of a wrapper among its siblings is not stable.
use super::{Element, LIMIT, Scope};
use anyhow::{Result, ensure};
use std::time::Instant;

#[derive(PartialEq)]
pub(super) struct Mount {
    pub host: Element,
    pub slot: Element,
}

// Follow only the desktop's browser layer at a fixed depth. No traversal
// into the conversation, the body of a site, frames or arbitrary groups.
pub(super) fn views(window: &Element, host: Element) -> Result<Vec<Scope>> {
    let mut views = Vec::new();
    if !host.desktop_root() {
        return Ok(views);
    }
    let start = Instant::now();
    let root = host.children()?;
    ensure!(
        root.len() == 1 && group(&root[0]),
        "unrecognized desktop browser shell"
    );
    let mut layers = limited_children(&root[0], start)?
        .into_iter()
        .filter(|node| group(node) && node.desktop_layer("overflow-visible"));
    let Some(layer) = layers.next() else {
        return Ok(views);
    };
    ensure!(layers.next().is_none(), "ambiguous desktop browser layer");
    // The desktop reparents the very same slot under a paint container
    // while presenting it. Never key a tab by child index or visibility.
    let mut slots = Vec::new();
    for group_node in limited_children(&layer, start)?.into_iter().filter(group) {
        if group_node.desktop_layer("[contain:paint]") {
            slots.extend(
                limited_children(&group_node, start)?
                    .into_iter()
                    .filter(group),
            );
        } else {
            slots.push(group_node);
        }
    }
    ensure!(slots.len() <= 64, "too many embedded tabs");
    for slot in slots {
        let mut mounted = false;
        for holder in limited_children(&slot, start)?.into_iter().filter(group) {
            for page in limited_children(&holder, start)? {
                if page.role().as_deref() != Some("AXWebArea") {
                    continue;
                }
                ensure!(!mounted, "ambiguous embedded document");
                mounted = true;
                views.push(Scope {
                    window: window.clone(),
                    tab: Some(holder.clone()),
                    first: page,
                    web_app_window: false,
                    mount: Some(Mount {
                        host: host.clone(),
                        slot: slot.clone(),
                    }),
                });
            }
        }
    }
    ensure!(start.elapsed() < LIMIT, "desktop view selection timed out");
    Ok(views)
}

fn group(node: &Element) -> bool {
    node.role().as_deref() == Some("AXGroup")
}

fn limited_children(node: &Element, start: Instant) -> Result<Vec<Element>> {
    ensure!(start.elapsed() < LIMIT, "desktop view selection timed out");
    let children = node.children()?;
    ensure!(children.len() <= 64, "desktop view too complex");
    Ok(children)
}
