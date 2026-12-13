"""Bundle the Windows skill and public SDK after building @uipilot/plugin-cli."""

import argparse
import hashlib
import posixpath
import re
import subprocess
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
NAME = "uipilot-public-plugin-windows"
SKILL = ROOT / "skills" / NAME
SKILL_FILES = (
    "SKILL.md", "agents/openai.yaml", "references/capabilities.md",
    "references/actions.md", "references/delivery.md", "scripts/deliver.mjs",
    "assets/quickstart/package.json", "assets/quickstart/package/plugin.json",
    "assets/quickstart/package/runtime.js", "assets/quickstart/tests/runtime.test.js",
    "assets/panel-actions/package.json", "assets/panel-actions/list-actions.js",
    "assets/panel-actions/list-actions.test.js",
)
SDK_FILES = (
    "docs/ui-guidelines.md", "docs/plugin-sdk/public-plugin-v1.md",
    "docs/plugin-sdk/public-plugin-developer-guide.md", "docs/plugin-sdk/plugin-examples.md",
    "docs/plugin-sdk/uipilot-plugin-v1.schema.json", "docs/plugin-sdk/uipilot-plugin-api-v1.d.ts",
    "docs/plugin-sdk/youdao-languages.json", "packages/plugin-cli/dist/cli.mjs",
    "packages/plugin-cli/dist/uipilot-plugin-v1.schema.json",
    "packages/plugin-cli/LICENSE", "packages/plugin-cli/THIRD_PARTY_NOTICES",
)
EXAMPLES = (
    "demo-return", "demo-panel", "demo-win", "demo-multi", "demo-settings",
    "demo-credentials", "demo-http", "demo-recovery", "demo-json-workbench",
    "demo-templates", "notes", "text-snippet", "clipboard-history", "ocr",
    "translate", "pomodoro",
)


def example_files():
    # Only tracked, public package resources. Exclude local builds, QA data and archives.
    paths = [f"examples/public-plugins/com.uipilot.{name}/package/" for name in EXAMPLES]
    tracked = subprocess.check_output(["git", "ls-files", "-z", "--", *paths], cwd=ROOT)
    files = set(tracked.decode("utf-8").rstrip("\0").split("\0"))
    for path in paths:
        if path + "plugin.json" not in files:
            raise ValueError(f"Missing example: {path}")
    for name in files:
        resource = name.split("/package/", 1)[1]
        if (resource in {"plugin.json", "icon.png", "assets/sounds/timer-alarm.wav"}
                or resource.endswith((".js", ".html", ".css"))):
            yield name


def offline_links(path, content, sdk):
    """Point example links at manifests and leave repo-only references as plain text."""
    folder = posixpath.dirname(path)

    def replace(match):
        label, href = match.groups()
        if href.startswith(("#", "https://", "http://")):
            return match[0]
        target = posixpath.normpath(posixpath.join(folder, href.split("#")[0]))
        if target in sdk:
            return match[0]
        if target == "skills/uipilot-public-plugin/SKILL.md":
            return f"[{label}](../../../../SKILL.md)"
        manifest = target.removesuffix("/README.md") + "/package/plugin.json"
        if manifest in sdk:
            return f"[{label}]({posixpath.relpath(manifest, folder)})"
        return f"{label}（源码仓库）"

    return re.sub(r"\[([^\]\n]+)\]\(([^)\n]+)\)", replace, content.decode()).encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New .zip path outside the skill directory")
    output = parser.parse_args().output.resolve()
    if output.suffix != ".zip" or output.is_relative_to(SKILL):
        parser.error("Choose a .zip path outside the skill directory")
    files = {name: (SKILL / name).read_bytes() for name in SKILL_FILES}
    sdk = set(SDK_FILES).union(example_files())
    for name in sdk:
        path = ROOT / name
        if path.resolve() != path or not path.is_file():
            raise ValueError(f"Missing or indirect file: {name}")
        content = path.read_bytes()
        if name.endswith(".md"):
            content = offline_links(name, content, sdk)
        files["assets/sdk/" + name] = content

    output.parent.mkdir(parents=True, exist_ok=True)
    with ZipFile(output, "x") as archive:
        for name, content in sorted(files.items()):
            entry = ZipInfo(f"{NAME}/{name}")
            entry.compress_type = ZIP_DEFLATED
            archive.writestr(entry, content)
    print(output)
    print("SHA-256", hashlib.sha256(output.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
