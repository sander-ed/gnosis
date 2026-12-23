"""Build all release wheels on an Apple Silicon Mac with rustup, Xcode CLT and uv."""

import hashlib
import os
import platform
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from check_release import require, smoke, verify_metadata


TARGETS = {
    "aarch64-apple-darwin": "macosx_11_0_arm64",
    "x86_64-apple-darwin": "macosx_11_0_x86_64",
    "aarch64-unknown-linux-gnu": "manylinux_2_28_aarch64",
    "x86_64-unknown-linux-gnu": "manylinux_2_28_x86_64",
}


def main():
    require(sys.platform == "darwin" and platform.machine() == "arm64", "Use an Apple Silicon Mac")
    version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    project = tomllib.loads(Path("pyproject.toml").read_text())
    distribution = project["project"]["name"]
    (maturin,) = project["build-system"]["requires"]
    dist = Path("dist", f"v{version}").resolve()
    dist.mkdir(parents=True, exist_ok=True)
    rustc = subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()
    env = dict(os.environ, PATH=f"{Path(rustc).parent}:{os.environ['PATH']}", MACOSX_DEPLOYMENT_TARGET="11.0")
    build = Path(os.getenv("CARGO_TARGET_DIR", "target")).resolve()
    checksums = []
    with tempfile.TemporaryDirectory(dir=dist) as staging:
        stage = Path(staging)
        for target, platform_tag in TARGETS.items():
            options = []
            uv_platform = target
            if "linux" in target:
                options = ["--zig", "--compatibility", "manylinux_2_28", "--auditwheel", "check"]
                # uv's generic GNU triples assume glibc 2.17, not our 2.28 baseline.
                uv_platform = target.split("-")[0] + "-manylinux_2_28"
            subprocess.run([
                "uvx", "--with", "ziglang==0.14.1", maturin, "build", "--release", "--locked",
                "--target", target, "--out", staging, *options,
            ], env=env, check=True)
            tag = f"py3-none-{platform_tag}"
            wheel = stage / f"{distribution.replace('-', '_')}-{version}-{tag}.whl"
            verify_metadata(wheel, distribution, version, tag)
            native = build / target / "release/gnosis"
            with tempfile.TemporaryDirectory() as tmp:
                install = Path(tmp)
                subprocess.run([
                    "uv", "pip", "install", "--offline", "--no-index", "--find-links", staging,
                    "--python-platform", uv_platform, "--target", tmp, f"{distribution}=={version}",
                ], check=True)
                binary = install / "bin/gnosis"
                require(binary.read_bytes() == native.read_bytes(), f"Wrong binary for {target}")
                description = subprocess.check_output(["file", "-b", str(binary)], text=True).strip()
                print(target, description)
                if "apple" in target:
                    arch = platform_tag.removeprefix("macosx_11_0_")
                    require("Mach-O" in description and arch in description, description)
                    output = subprocess.check_output([binary, "--version"], text=True)
                    require(output.strip() == f"gnosis {version}", f"Wrong version for {target}")
                else:
                    arch = "aarch64" if target.startswith("aarch64") else "x86-64"
                    require("ELF 64-bit" in description and arch in description, description)
            if target == "aarch64-apple-darwin":
                with tempfile.TemporaryDirectory() as tmp:
                    smoke(Path(tmp), wheel, native, version, distribution)
            checksums.append(f"{hashlib.sha256(wheel.read_bytes()).hexdigest()}  {wheel.name}\n")
        for wheel in stage.glob("*.whl"):
            wheel.replace(dist / wheel.name)
        (dist / "SHA256SUMS").write_text("".join(checksums), encoding="ascii")
    print(dist)


if __name__ == "__main__":
    main()
