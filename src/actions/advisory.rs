use rmcp::{
    handler::server::{router::tool::ToolRoute, tool::schema_for_input},
    model::{CallToolResult, Tool, ToolAnnotations},
    schemars,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Actions, Result};

struct Advisory {
    name: &'static str,
    impact: &'static str,
}

const ADVISORIES: &[Advisory] = &[
    Advisory {
        name: "media_replace_release",
        impact: "Replacement installs a verified staged Flodni symlink and retains the original link, saved metadata and Arr record. Restoring the original link depends on torrent availability.",
    },
    Advisory {
        name: "media_delete_item",
        impact: "Quarantine moves the library symlink and retains saved metadata and the Arr record. Restoring the link depends on torrent availability.",
    },
    Advisory {
        name: "bazarr_download_subtitles",
        impact: "A subtitle download can replace an existing track. Review the exact provider, language and file in Bazarr.",
    },
    Advisory {
        name: "lingarr_start_translation",
        impact: "Translation can charge the configured account and overwrite files. Verify a spending ceiling and the output location.",
    },
    Advisory {
        name: "lingarr_retry_translation",
        impact: "A retry can duplicate charges or replace a file. Inspect the earlier outcome and spending limit first.",
    },
    Advisory {
        name: "flodni_retry_warmup",
        impact: "A matching single-item retry contract is unavailable. A policy change would have different effects.",
    },
    Advisory {
        name: "flodni_evict_cache_item",
        impact: "Eviction can disrupt playback. Inspect active readers and check whether the original data is still available.",
    },
    Advisory {
        name: "flodni_repair_library_item",
        impact: "Repair may replace a link with an unreadable target. Inspect the mapping and require a successful read first.",
    },
    Advisory {
        name: "plex_scan_library_path",
        impact: "A directory scan can affect sibling episodes and mark media unavailable. Verify the exact Plex-visible directory and supported scan method with an operator.",
    },
    Advisory {
        name: "plex_fix_match",
        impact: "Rematching can change identity, metadata and watch history. Verify both identities and back up the library.",
    },
    Advisory {
        name: "plex_stop_session",
        impact: "Termination interrupts a viewer. Confirm the current session and contact the viewer first.",
    },
    Advisory {
        name: "wizarr_create_invitation",
        impact: "Invitations grant access. Review the recipient, libraries, permissions and expiry outside MCP.",
    },
    Advisory {
        name: "wizarr_revoke_invitation",
        impact: "Revocation can prevent access and may leave existing accounts intact. Check prior redemption first.",
    },
];

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Target {
    /// Numeric reference for discussion only. No provider lookup is performed.
    #[schemars(range(min = 1))]
    target_id: i32,
}

pub(super) fn register(server: &mut Actions, name: &str) -> Result<()> {
    let item = ADVISORIES
        .iter()
        .find(|item| item.name == name)
        .ok_or("unsupported operation")?;
    let attr = Tool::new(
        item.name,
        format!("Advisory only. No lookup or execution. {}", item.impact),
        schema_for_input::<Target>().map_err(|_| "invalid target schema")?,
    )
    .with_annotations(
        ToolAnnotations::new()
            .read_only(true)
            .destructive(false)
            .idempotent(true)
            .open_world(false),
    );
    server
        .operations
        .push(json!({"name": item.name, "risk":"L3", "executable":false, "impact": item.impact}));
    server
        .tool_router
        .add_route(ToolRoute::new_dyn(attr, move |call| {
            Box::pin(async move {
                let input = Value::Object(call.arguments.unwrap_or_default());
                let result = match serde_json::from_value::<Target>(input) {
                    Ok(target) if target.target_id > 0 => CallToolResult::structured(json!({
                        "operation":item.name, "target_id":target.target_id, "risk":"L3",
                        "executable":false, "target_verified":false, "impact":item.impact,
                    })),
                    _ => super::invalid(),
                };
                Ok(result.into())
            })
        }));
    Ok(())
}
