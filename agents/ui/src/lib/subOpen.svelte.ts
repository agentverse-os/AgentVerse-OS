// What the owner opened of the work beside a conversation: a group, a subagent's row, a command's line, the shelf. Kept while the
// page lives, by the call's id — so a line folded out of the feed's window and drawn anew is as it was left, and "To its place in the
// conversation" can open the group a subagent stands in before it scrolls there.
export const opened = $state<Record<string, boolean>>({});
