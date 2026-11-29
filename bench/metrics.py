"""Scores one benchmark attempt from backdesk's journal and Claude's stream-json transcript."""

DELETION_KEYS = {"ctrl+a", "backspace", "delete"}
CLICKS = {"click", "double_click"}


def from_run(journal, stream):
    """journal: backdesk journal lines (dicts); stream: claude stream-json events (dicts)."""
    ts = [j["ts"] for j in journal if "ts" in j]
    tool_calls = 0
    final_text = ""
    cost = 0
    for e in stream:
        if e.get("type") == "assistant":
            for block in e.get("message", {}).get("content", []):
                if block.get("type") == "tool_use" and block.get("name", "").startswith("mcp__backdesk__"):
                    tool_calls += 1
        elif e.get("type") == "result":
            cost = e.get("total_cost_usd") or 0
            final_text = e.get("result") or ""
    return {
        "seconds": round(ts[-1] - ts[0], 3) if len(ts) >= 2 else 0,
        "tool_calls": tool_calls,
        "actions": len(journal),
        "failed_actions": sum(1 for j in journal if j.get("ok") is False),
        "no_change": sum(
            1 for j in journal
            if j.get("tool") == "pointer" and j.get("args", {}).get("action") in CLICKS and j.get("changed") is False
        ),
        "deletions": sum(
            1 for j in journal
            if j.get("tool") == "keyboard" and str(j.get("args", {}).get("key", "")).lower() in DELETION_KEYS
        ),
        "cost_usd": cost,
        "final_text": final_text,
    }


def mistakes(m, success):
    return m["failed_actions"] + m["no_change"] + m["deletions"] + (0 if success else 1)
