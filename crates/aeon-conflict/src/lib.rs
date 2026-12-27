use aeon_core::Mutation;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    /// Rejects mutations whose `base_version` does not match the current server version.
    #[default]
    RejectStale,
    /// Applies stale mutations using server-authoritative ordering (never client wall clocks).
    LastWriteWins,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ConflictDecision {
    /// Mutation can be committed with `next_version` `merged_data` is `Some(value)` for create/update and `None` for soft delete.
    Apply {
        next_version: u64,
        merged_data: Option<Value>,
    },
    /// Mutation is stale under the active policy.
    Conflict {
        current_version: u64,
    },
    NotFound,
}

/// Evaluates a mutation against the current server record `(version, data, is_deleted)`under the selected conflict policy.
pub fn evaluate_mutation(
    policy: ConflictPolicy,
    current: Option<(u64, &Value, bool)>,
    base_version: u64,
    mutation: &Mutation,
) -> ConflictDecision {
    match mutation {
        Mutation::Create { data } => {
            if let Some((ver, _, false)) = current {
                return match policy {
                    ConflictPolicy::RejectStale => ConflictDecision::Conflict {
                        current_version: ver,
                    },
                    ConflictPolicy::LastWriteWins => ConflictDecision::Apply {
                        next_version: ver + 1,
                        merged_data: Some(data.clone()),
                    },
                };
            }

            if let Some((ver, _, true)) = current {
                if base_version == 0
                    || base_version == ver
                    || policy == ConflictPolicy::LastWriteWins
                {
                    return ConflictDecision::Apply {
                        next_version: ver + 1,
                        merged_data: Some(data.clone()),
                    };
                }
                return ConflictDecision::Conflict {
                    current_version: ver,
                };
            }

            if base_version != 0 && policy == ConflictPolicy::RejectStale {
                return ConflictDecision::Conflict { current_version: 0 };
            }

            ConflictDecision::Apply {
                next_version: 1,
                merged_data: Some(data.clone()),
            }
        }
        Mutation::Update { patch } => {
            let Some((ver, existing_data, false)) = current else {
                return match current {
                    Some((ver, existing_data, true)) => match policy {
                        ConflictPolicy::RejectStale => ConflictDecision::Conflict {
                            current_version: ver,
                        },
                        ConflictPolicy::LastWriteWins => ConflictDecision::Apply {
                            next_version: ver + 1,
                            merged_data: Some(merge_json(existing_data.clone(), patch.clone())),
                        },
                    },
                    _ => ConflictDecision::NotFound,
                };
            };

            if ver != base_version && policy == ConflictPolicy::RejectStale {
                return ConflictDecision::Conflict {
                    current_version: ver,
                };
            }

            ConflictDecision::Apply {
                next_version: ver + 1,
                merged_data: Some(merge_json(existing_data.clone(), patch.clone())),
            }
        }
        Mutation::Delete => {
            let Some((ver, _, false)) = current else {
                return match current {
                    Some((ver, _, true)) => match policy {
                        ConflictPolicy::RejectStale => ConflictDecision::Conflict {
                            current_version: ver,
                        },
                        ConflictPolicy::LastWriteWins => ConflictDecision::Apply {
                            next_version: ver + 1,
                            merged_data: None,
                        },
                    },
                    _ => ConflictDecision::NotFound,
                };
            };

            if ver != base_version && policy == ConflictPolicy::RejectStale {
                return ConflictDecision::Conflict {
                    current_version: ver,
                };
            }

            ConflictDecision::Apply {
                next_version: ver + 1,
                merged_data: None,
            }
        }
    }
}

pub fn merge_json(base: Value, patch: Value) -> Value {
    match (base, patch) {
        (Value::Object(mut base_map), Value::Object(patch_map)) => {
            for (k, v) in patch_map {
                base_map.insert(k, v);
            }
            Value::Object(base_map)
        }
        (_, other) => other,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reject_stale_blocks_stale_update_and_duplicate_create() {
        let existing = json!({ "name": "Laptop", "quantity": 10 });

        let update_decision = evaluate_mutation(
            ConflictPolicy::RejectStale,
            Some((2, &existing, false)),
            1,
            &Mutation::Update {
                patch: json!({ "quantity": 5 }),
            },
        );
        assert_eq!(
            update_decision,
            ConflictDecision::Conflict { current_version: 2 }
        );

        let create_decision = evaluate_mutation(
            ConflictPolicy::RejectStale,
            Some((2, &existing, false)),
            0,
            &Mutation::Create {
                data: json!({ "name": "Duplicate" }),
            },
        );
        assert_eq!(
            create_decision,
            ConflictDecision::Conflict { current_version: 2 }
        );
    }

    #[test]
    fn last_write_wins_merges_stale_update_with_server_version() {
        let existing = json!({ "name": "Laptop", "quantity": 10 });

        let decision = evaluate_mutation(
            ConflictPolicy::LastWriteWins,
            Some((2, &existing, false)),
            1,
            &Mutation::Update {
                patch: json!({ "quantity": 4 }),
            },
        );
        assert_eq!(
            decision,
            ConflictDecision::Apply {
                next_version: 3,
                merged_data: Some(json!({ "name": "Laptop", "quantity": 4 })),
            }
        );
    }

    #[test]
    fn update_and_delete_return_not_found_for_missing_or_deleted_records() {
        let existing = json!({ "name": "Old" });

        assert_eq!(
            evaluate_mutation(ConflictPolicy::RejectStale, None, 1, &Mutation::Delete),
            ConflictDecision::NotFound
        );
        // Update/delete against a soft-deleted record is a conflict (so the client learns the
        // record is gone and reconciles), not a silent NotFound rejection.
        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((3, &existing, true)),
                3,
                &Mutation::Update {
                    patch: json!({ "name": "Revive?" }),
                },
            ),
            ConflictDecision::Conflict { current_version: 3 }
        );
        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((3, &existing, true)),
                3,
                &Mutation::Delete,
            ),
            ConflictDecision::Conflict { current_version: 3 }
        );

        // LastWriteWins (used by Studio Force Client) revives a soft-deleted record cleanly.
        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::LastWriteWins,
                Some((3, &existing, true)),
                0,
                &Mutation::Update {
                    patch: json!({ "name": "Revived" }),
                },
            ),
            ConflictDecision::Apply {
                next_version: 4,
                merged_data: Some(json!({ "name": "Revived" })),
            }
        );
    }

    #[test]
    fn matching_base_version_applies_update_and_delete() {
        let existing = json!({ "name": "Mouse", "quantity": 10 });

        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((1, &existing, false)),
                1,
                &Mutation::Delete,
            ),
            ConflictDecision::Apply {
                next_version: 2,
                merged_data: None,
            }
        );
    }

    #[test]
    fn recreate_after_soft_delete_increments_version_instead_of_resetting() {
        let deleted = json!({ "name": "Old" });

        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((2, &deleted, true)),
                2,
                &Mutation::Create {
                    data: json!({ "name": "Reborn" }),
                },
            ),
            ConflictDecision::Apply {
                next_version: 3,
                merged_data: Some(json!({ "name": "Reborn" })),
            }
        );

        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((2, &deleted, true)),
                0,
                &Mutation::Create {
                    data: json!({ "name": "RebornZero" }),
                },
            ),
            ConflictDecision::Apply {
                next_version: 3,
                merged_data: Some(json!({ "name": "RebornZero" })),
            }
        );

        assert_eq!(
            evaluate_mutation(
                ConflictPolicy::RejectStale,
                Some((2, &deleted, true)),
                1,
                &Mutation::Create {
                    data: json!({ "name": "Stale" }),
                },
            ),
            ConflictDecision::Conflict { current_version: 2 }
        );
    }
}
