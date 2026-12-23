"""Run after a release wheel build: uv run --isolated --no-project --python 3.13
scripts/check_release.py <Rust target triple> <wheel directory>.
"""

import hashlib
import json
import os
import platform
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile
from email.parser import BytesParser
from pathlib import Path


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def check_platform(target):
    machine = platform.machine().lower()
    arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)
    host = subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
    require(
        f"host: {target}" in host and target.startswith(f"{arch}-"),
        f"Expected native {target}, got {sys.platform}/{machine} and {host}",
    )
    if sys.platform == "linux":
        return f"manylinux_2_28_{arch}"
    if sys.platform == "darwin":
        return "macosx_11_0_arm64" if arch == "aarch64" else "macosx_11_0_x86_64"
    if sys.platform == "win32":
        return "win_arm64" if arch == "aarch64" else "win_amd64"
    raise SystemExit(f"Unsupported OS: {sys.platform}")


def smoke(project, wheel, native, version, distribution):
    # Exercise package-name resolution without publishing or contacting PyPI.
    index = project / "simple" / distribution
    index.mkdir(parents=True)
    (index / "index.html").write_text(f'<a href="{wheel.as_uri()}">{wheel.name}</a>', encoding="utf-8")
    env = dict(
        {key: value for key, value in os.environ.items() if not key.startswith("UV_")},
        UV_DEFAULT_INDEX=index.parent.as_uri(),
        UV_CACHE_DIR=str(project / "uv-cache"),
        UV_NO_CONFIG="1",
        UV_NO_BUILD="1",
        UV_OFFLINE="1",
        UV_PYTHON=sys.executable,
        UV_PROJECT_ENVIRONMENT=str(project / ".venv"),
        UV_TOOL_DIR=str(project / "tools"),
        UV_TOOL_BIN_DIR=str(project / "tools-bin"),
        GNOSIS_CACHE_DIR=str(project / "cache"),
    )
    env.pop("VIRTUAL_ENV", None)

    def run(*args):
        return subprocess.check_output(args, cwd=project, env=env, encoding="utf-8").strip()

    run("uv", "init", "--bare", "--no-workspace", "--name", "consumer")
    run("uv", "add", "--dev", distribution)
    installed = project / ".venv" / ("Scripts" if os.name == "nt" else "bin") / native.name
    require(installed.read_bytes() == native.read_bytes(), "Installed CLI differs from native executable")

    cli = ("uv", "run", "--locked", "gnosis")
    expected = f"gnosis {version}"
    require(run(native, "--version") == run(*cli, "--version") == expected, "CLI version mismatch")
    demo = json.loads(run(*cli, "demo", "--json"))
    require(demo == json.loads(run(native, "demo", "--json")), "Demo results differ")
    require(
        demo["outcome"] == "review" and demo["findings"][0]["relation"] == "possible_conflict",
        "Expected the demo to find a possible conflict",
    )

    run(*cli, "create", "policy", "--owner", "Records")
    body = "Keep records for 90 days."
    run(*cli, "new", "policy", "rules/retention", "--title", "Retention", "--body", body)
    page = json.loads(run(*cli, "show", "policy", "rules/retention", "--json"))
    require(body in page["document"]["markdown"], "Installed CLI failed to read back the rule")
    report = json.loads(run(*cli, "lint", "--json"))
    require(
        report["outcome"] == "passed" and report["coverage"]["documents"] == 2,
        "Installed CLI failed to lint the pack",
    )

    run("uv", "tool", "install", distribution)
    tool = project / "tools-bin" / native.name
    require(run(tool, "--version") == expected, "uv tool version mismatch")


def archive(native, stem):
    if os.name == "nt":
        path = Path(f"{stem}.zip")
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as package:
            package.write(native, native.name)
            package.write("LICENSE")
    else:
        path = Path(f"{stem}.tar.gz")
        with tarfile.open(path, "w:gz") as package:
            package.add(native, native.name)
            package.add("LICENSE")
    return path


def verify_metadata(wheel, distribution, version, tag):
    name = f"{distribution.replace('-', '_')}-{version}"
    with zipfile.ZipFile(wheel) as package:
        info = f"{name}.dist-info"
        metadata = BytesParser().parsebytes(package.read(f"{info}/METADATA"))
        require(
            metadata["Name"] == distribution
            and metadata["Version"] == version
            and not metadata["Requires-Dist"],
            "Invalid CLI metadata or unexpected dependencies",
        )
        tags = BytesParser().parsebytes(package.read(f"{info}/WHEEL")).get_all("Tag")
        require(tags == [tag], f"Expected wheel tag {tag}, got {tags}")


def main(target, dist):
    tag = f"py3-none-{check_platform(target)}"
    version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    distribution = tomllib.loads(Path("pyproject.toml").read_text())["project"]["name"]
    name = f"{distribution.replace('-', '_')}-{version}"
    wheel = dist / f"{name}-{tag}.whl"
    require(list(dist.glob("*.whl")) == [wheel], f"Expected exactly one wheel: {wheel}")
    verify_metadata(wheel, distribution, version, tag)
    build = Path(os.getenv("CARGO_TARGET_DIR", "target")).resolve()
    native = build / target / "release" / ("gnosis.exe" if os.name == "nt" else "gnosis")
    with tempfile.TemporaryDirectory(dir=build) as project:
        smoke(Path(project), wheel, native, version, distribution)
    standalone = archive(native, dist / f"gnosis-{version}-{target}")
    checksums = "".join(
        f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in (wheel, standalone)
    )
    (dist / "SHA256SUMS").write_text(checksums, encoding="ascii", newline="\n")
    print(checksums, end="")


if __name__ == "__main__":
    main(sys.argv[1], Path(sys.argv[2]).resolve())
