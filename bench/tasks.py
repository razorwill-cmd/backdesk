"""The benchmark's tasks (tasks.toml) and the database reset run before each attempt."""
import copy
import tomllib
from dataclasses import dataclass

ACCOUNT = "claude-test@example.com"

PREAMBLE = (
    "You are operating the user's web app on backdesk, your hidden desktop. "
    "Open http://localhost:8095 with the browser tool. The test account is "
    f"{ACCOUNT}; type its password with the keyboard tool's secret \"test-account\" "
    "— never ask for it. Use only backdesk tools. When finished, reply with DONE "
    "and any answer asked for.\n\nTask: "
)

RESET_SQL = [
    f"UPDATE users SET defaultTheme = 'system', avatar = 'avatar11' WHERE email = '{ACCOUNT}'",
    f"DELETE n FROM notes n JOIN users u ON u.id = n.userId WHERE u.email = '{ACCOUNT}'",
    "DELETE FROM signup_invites WHERE note LIKE 'bench-%'",
]


def _fill(value, marker):
    if isinstance(value, str):
        return value.replace("{marker}", marker)
    if isinstance(value, list):
        return [_fill(v, marker) for v in value]
    if isinstance(value, dict):
        return {k: _fill(v, marker) for k, v in value.items()}
    return value


@dataclass
class Task:
    id: str
    prompt: str
    check: dict

    def render(self, marker):
        return PREAMBLE + self.prompt.replace("{marker}", marker)

    def check_for(self, marker):
        """The check with this attempt's marker filled in."""
        return _fill(copy.deepcopy(self.check), marker)


def load(path):
    with open(path, "rb") as f:
        data = tomllib.load(f)
    return [Task(t["id"], t["prompt"].strip(), t["check"]) for t in data["task"]]
