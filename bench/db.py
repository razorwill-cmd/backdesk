"""Read and reset the app's database (the running learning-with-ai MySQL container).

SQL is handed to the container as an environment variable, never spliced into the
shell command line.
"""
import subprocess

CONTAINER = "learning-with-ai-db-1"
SCRIPT = 'MYSQL_PWD="$MYSQL_PASSWORD" mysql -h127.0.0.1 -ulearning learning_ai_db -N -B -e "$Q"'


def query(sql):
    """Runs one SQL statement; returns rows as lists of strings."""
    r = subprocess.run(
        ["docker", "exec", "-e", f"Q={sql}", CONTAINER, "sh", "-c", SCRIPT],
        capture_output=True, text=True, timeout=30,
    )
    if r.returncode != 0:
        raise RuntimeError(f"mysql failed: {r.stderr.strip()}")
    return [line.split("\t") for line in r.stdout.splitlines()]


def scalar(sql):
    rows = query(sql)
    return rows[0][0] if rows and rows[0] else None
