//! Shared Quick Actions slot layout and priority-aware overflow demotion engine (`comp-egui-kit`).
//!
//! Used by Viewer, Manager, and Editor top toolbars so `Separator`, repeatable `Spring`, and
//! `pinned` overflow demotion behave identically across all 3 apps.

/// One item in the caller's configured quick-action strip before layout resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarEntry<A> {
    Action(A),
    Separator,
    Spring,
}

/// Resolved contiguous strip element: either a group of visible actions (separated from adjacent
/// groups within the same run by hairline separators) or an expanding flexible spring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolbarSlot<A> {
    Group(Vec<A>),
    Spring,
}

/// Collapse an ordered slice of [`ToolbarEntry`] items into normalized [`ToolbarSlot`]s:
/// - Drops `hidden` actions
/// - Strips leading/trailing/adjacent separators within each run
/// - Preserves a leading spring (pushing all groups right), while stripping trailing/adjacent
///   springs and never separating across a spring
pub fn build_toolbar_slots<A: Copy + PartialEq>(
    entries: &[ToolbarEntry<A>],
    hidden: &[A],
) -> Vec<ToolbarSlot<A>> {
    let mut slots: Vec<ToolbarSlot<A>> = Vec::new();
    let mut current: Vec<A> = Vec::new();
    let flush_group = |current: &mut Vec<A>, slots: &mut Vec<ToolbarSlot<A>>| {
        if !current.is_empty() {
            slots.push(ToolbarSlot::Group(std::mem::take(current)));
        }
    };

    for &entry in entries {
        match entry {
            ToolbarEntry::Action(act) if !hidden.contains(&act) => {
                if !current.contains(&act) {
                    current.push(act);
                }
            }
            ToolbarEntry::Action(_) => {}
            ToolbarEntry::Separator => {
                flush_group(&mut current, &mut slots);
            }
            ToolbarEntry::Spring => {
                flush_group(&mut current, &mut slots);
                if !matches!(slots.last(), Some(ToolbarSlot::Spring)) {
                    slots.push(ToolbarSlot::Spring);
                }
            }
        }
    }
    flush_group(&mut current, &mut slots);
    while matches!(slots.last(), Some(ToolbarSlot::Spring)) {
        slots.pop();
    }
    slots
}

/// Measure fixed pixel width of `slots` with uniform `btn_w` action buttons.
pub fn measure_fixed_slots_width<A>(
    slots: &[ToolbarSlot<A>],
    overflow_button_side: Option<f32>,
    btn_w: f32,
    gap: f32,
    sep_w: f32,
) -> f32 {
    let group_width = |cnt: usize| -> f32 {
        if cnt == 0 {
            0.0
        } else {
            (cnt as f32) * btn_w + ((cnt - 1) as f32) * gap
        }
    };
    let mut total = 0.0;
    let mut run: Vec<usize> = Vec::new();
    let flush = |run: &mut Vec<usize>, total: &mut f32| {
        if !run.is_empty() {
            let w = group_width(run.iter().sum()) + ((run.len() - 1) as f32) * (gap + sep_w + gap);
            *total += w;
            run.clear();
        }
    };
    for slot in slots {
        match slot {
            ToolbarSlot::Group(actions) if !actions.is_empty() => run.push(actions.len()),
            ToolbarSlot::Spring => flush(&mut run, &mut total),
            ToolbarSlot::Group(_) => {}
        }
    }
    flush(&mut run, &mut total);
    if let Some(overflow_side) = overflow_button_side {
        if total > 0.0 {
            total += gap + sep_w + gap;
        }
        total += overflow_side;
    }
    total
}

/// Resolve the minimal subset of actions that must overflow into the `...` menu so the
/// remaining slots plus `right_reserved_w` fit inside `row_width`. Unpinned actions demote before
/// pinned actions in `demotion_order`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_overflow_with_priority<A: Copy + PartialEq>(
    row_width: f32,
    right_reserved_w: f32,
    inter_gap: f32,
    entries: &[ToolbarEntry<A>],
    demotion_order: &[A],
    is_visible: impl Fn(A) -> bool,
    is_pinned: impl Fn(A) -> bool,
    overflow_btn_side: f32,
    btn_w: f32,
    gap: f32,
    sep_w: f32,
) -> Vec<A> {
    let mut unpinned_pool: Vec<A> = Vec::new();
    let mut pinned_pool: Vec<A> = Vec::new();
    for &act in demotion_order {
        if !is_visible(act) {
            continue;
        }
        if is_pinned(act) {
            pinned_pool.push(act);
        } else {
            unpinned_pool.push(act);
        }
    }
    let mut demotion_pool = unpinned_pool;
    demotion_pool.extend(pinned_pool);

    for k in 0..=demotion_pool.len() {
        let hidden = &demotion_pool[..k];
        let slots = build_toolbar_slots(entries, hidden);
        let center_w = measure_fixed_slots_width(
            &slots,
            (k > 0).then_some(overflow_btn_side),
            btn_w,
            gap,
            sep_w,
        );
        let gap_used = if center_w > 0.0 && right_reserved_w > 0.0 {
            inter_gap
        } else {
            0.0
        };
        if center_w + right_reserved_w + gap_used <= row_width {
            return hidden.to_vec();
        }
    }
    demotion_pool
}

/// Equal per-spring width for `slots` inside `available_w` after subtracting `fixed_w`.
pub fn distribute_spring_width<A>(available_w: f32, fixed_w: f32, slots: &[ToolbarSlot<A>]) -> f32 {
    distribute_spring_width_with_gap(available_w, fixed_w, 0.0, slots, false)
}

/// Equal per-spring width for `slots` inside `available_w`, subtracting `fixed_w` and the
/// horizontal `gap` (`item_spacing.x`) consumed around each allocated [`ToolbarSlot::Spring`].
pub fn distribute_spring_width_with_gap<A>(
    available_w: f32,
    fixed_w: f32,
    gap: f32,
    slots: &[ToolbarSlot<A>],
    has_trailing_widget: bool,
) -> f32 {
    let mut spring_count = 0usize;
    let mut spring_gaps = 0usize;
    for (idx, slot) in slots.iter().enumerate() {
        if matches!(slot, ToolbarSlot::Spring) {
            spring_count += 1;
            if idx > 0 {
                spring_gaps += 1;
            }
            if idx + 1 < slots.len() || has_trailing_widget {
                spring_gaps += 1;
            }
        }
    }
    if spring_count == 0 {
        0.0
    } else {
        ((available_w - fixed_w - (spring_gaps as f32) * gap) / spring_count as f32).max(0.0)
    }
}

/// Indexed representation of non-`Copy` toolbar entries (e.g., mixed built-in and
/// `"plugin:<plugin_id>:<action_id>"` tokens) mapped onto `usize` indices so callers
/// can run [`build_toolbar_slots`] and [`resolve_overflow_with_priority`] uniformly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedToolbarEntries<'a, T> {
    pub tokens: Vec<&'a T>,
    pub entries: Vec<ToolbarEntry<usize>>,
}

/// Map an arbitrary slice of `ToolbarEntry<T>` (where `T: PartialEq` does not need to be `Copy`)
/// into deduplicated token references and `ToolbarEntry<usize>` indices.
pub fn index_toolbar_entries<T: PartialEq>(
    entries: &[ToolbarEntry<T>],
) -> IndexedToolbarEntries<'_, T> {
    let mut tokens: Vec<&T> = Vec::new();
    let mut indexed: Vec<ToolbarEntry<usize>> = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            ToolbarEntry::Action(token) => {
                let idx = if let Some(pos) = tokens.iter().position(|t| *t == token) {
                    pos
                } else {
                    tokens.push(token);
                    tokens.len() - 1
                };
                indexed.push(ToolbarEntry::Action(idx));
            }
            ToolbarEntry::Separator => indexed.push(ToolbarEntry::Separator),
            ToolbarEntry::Spring => indexed.push(ToolbarEntry::Spring),
        }
    }
    IndexedToolbarEntries {
        tokens,
        entries: indexed,
    }
}

/// Priority-aware overflow resolver for non-`Copy` action tokens indexed via [`index_toolbar_entries`].
/// Returns the `usize` indices into `indexed.tokens` that must demote to the `...` overflow menu.
#[allow(clippy::too_many_arguments)]
pub fn resolve_overflow_indexed_with_priority<T: PartialEq>(
    row_width: f32,
    right_reserved_w: f32,
    inter_gap: f32,
    indexed: &IndexedToolbarEntries<'_, T>,
    demotion_order: &[T],
    is_visible: impl Fn(&T) -> bool,
    is_pinned: impl Fn(&T) -> bool,
    overflow_btn_side: f32,
    btn_w: f32,
    gap: f32,
    sep_w: f32,
) -> Vec<usize> {
    let mut demotion_indices: Vec<usize> = Vec::with_capacity(demotion_order.len());
    for token in demotion_order {
        if let Some(idx) = indexed.tokens.iter().position(|t| *t == token)
            && !demotion_indices.contains(&idx)
        {
            demotion_indices.push(idx);
        }
    }
    resolve_overflow_with_priority(
        row_width,
        right_reserved_w,
        inter_gap,
        &indexed.entries,
        &demotion_indices,
        |idx| indexed.tokens.get(idx).is_some_and(|t| is_visible(t)),
        |idx| indexed.tokens.get(idx).is_some_and(|t| is_pinned(t)),
        overflow_btn_side,
        btn_w,
        gap,
        sep_w,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_demotes_unpinned_before_pinned_and_collapses_springs() {
        let entries = [
            ToolbarEntry::Action(1u8),
            ToolbarEntry::Spring,
            ToolbarEntry::Separator,
            ToolbarEntry::Action(2),
            ToolbarEntry::Action(3),
            ToolbarEntry::Spring,
        ];
        let slots = build_toolbar_slots(&entries, &[2, 3]);
        assert_eq!(slots, vec![ToolbarSlot::Group(vec![1])]);

        let demoted = resolve_overflow_with_priority(
            110.0,
            28.0,
            8.0,
            &entries,
            &[1, 2, 3],
            |_| true,
            |id| id == 1,
            28.0,
            28.0,
            4.0,
            1.0,
        );
        assert!(demoted.contains(&2));
        assert!(!demoted.contains(&1), "pinned action 1 stays visible first");
    }

    #[test]
    fn mixed_builtin_and_plugin_tokens_index_and_demote_cleanly() {
        let entries = vec![
            ToolbarEntry::Action("builtin:open".to_owned()),
            ToolbarEntry::Separator,
            ToolbarEntry::Action("plugin:org.photon.ocr:panel".to_owned()),
            ToolbarEntry::Spring,
            ToolbarEntry::Action("plugin:org.photon.upscale:run".to_owned()),
            ToolbarEntry::Action("plugin:org.photon.batch:run".to_owned()),
        ];
        let indexed = index_toolbar_entries(&entries);
        assert_eq!(indexed.tokens.len(), 4);

        let demotion_order = vec![
            "plugin:org.photon.upscale:run".to_owned(),
            "plugin:org.photon.batch:run".to_owned(),
            "plugin:org.photon.ocr:panel".to_owned(),
            "builtin:open".to_owned(),
        ];
        let hidden = resolve_overflow_indexed_with_priority(
            145.0,
            28.0,
            8.0,
            &indexed,
            &demotion_order,
            |_| true,
            |tok| tok == "builtin:open" || tok == "plugin:org.photon.ocr:panel",
            28.0,
            28.0,
            4.0,
            1.0,
        );
        let hidden_tokens: Vec<&str> = hidden
            .iter()
            .map(|&idx| indexed.tokens[idx].as_str())
            .collect();
        assert_eq!(
            hidden_tokens,
            vec![
                "plugin:org.photon.upscale:run",
                "plugin:org.photon.batch:run",
            ]
        );

        let slots = build_toolbar_slots(&indexed.entries, &hidden);
        assert_eq!(
            slots,
            vec![ToolbarSlot::Group(vec![0]), ToolbarSlot::Group(vec![1])]
        );
    }

    #[test]
    fn leading_spring_and_spring_after_first_separator_are_preserved() {
        // Spring at position 0 pushes all groups right.
        let leading = [
            ToolbarEntry::Spring,
            ToolbarEntry::Action(1u8),
            ToolbarEntry::Action(2),
        ];
        let slots = build_toolbar_slots(&leading, &[]);
        assert_eq!(
            slots,
            vec![ToolbarSlot::Spring, ToolbarSlot::Group(vec![1, 2])]
        );
        let w = distribute_spring_width_with_gap(200.0, 60.0, 4.0, &slots, false);
        assert_eq!(w, 200.0 - 60.0 - 4.0);

        // Leading separator before spring still leaves the leading spring intact.
        let after_leading_sep = [
            ToolbarEntry::Separator,
            ToolbarEntry::Spring,
            ToolbarEntry::Action(1u8),
        ];
        assert_eq!(
            build_toolbar_slots(&after_leading_sep, &[]),
            vec![ToolbarSlot::Spring, ToolbarSlot::Group(vec![1])]
        );

        // First separator between groups followed by spring keeps the spring (and promotes it
        // to leading if the first group is hidden).
        let after_first_sep = [
            ToolbarEntry::Action(1u8),
            ToolbarEntry::Separator,
            ToolbarEntry::Spring,
            ToolbarEntry::Action(2),
        ];
        assert_eq!(
            build_toolbar_slots(&after_first_sep, &[]),
            vec![
                ToolbarSlot::Group(vec![1]),
                ToolbarSlot::Spring,
                ToolbarSlot::Group(vec![2]),
            ]
        );
        assert_eq!(
            build_toolbar_slots(&after_first_sep, &[1]),
            vec![ToolbarSlot::Spring, ToolbarSlot::Group(vec![2])]
        );

        // If all actions are hidden, a leading spring collapses cleanly.
        assert!(build_toolbar_slots(&leading, &[1, 2]).is_empty());
    }
}
