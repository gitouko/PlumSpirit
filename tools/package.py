#!/usr/bin/env python3
"""Package PlumSpirit: the portable Windows build and its matching source.

    python3 tools/package.py OUT_DIR [--exe PlumSpirit.exe] [--soundfont GeneralUser-GS.sf2]
                             [--exe-commit REV] [--receipt BUILD_RECEIPT.json]

Writes to OUT_DIR (which must not hold a delivery yet):
    PlumSpirit-v<version>-win64.zip     program, guide, licenses, Lua API and examples, SoundFont
    PlumSpirit-source-v<version>.zip    the source it was built from
    SHA256SUMS.txt, package.json        hashes and the inventory of every packed file

In a Git repository the committed HEAD is packaged and the EXE must have been
built from it: pass --exe-commit when later commits changed only files that are
not compiled in. In an unpacked source archive the folder itself is packaged and
the EXE's origin is recorded as not checked.

Without --exe the default output of the GNU cross-build
(tools/build_windows_gnu.sh) or of the MSVC build is used. --receipt adds the
record of a real start on Windows (JSON with exe_sha256 and
windows_smoke.exit_code). Nothing is uploaded or published.
"""
import argparse
import hashlib
import json
import subprocess
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOUNDFONT = "9575028c7a1f589f5770fccc8cff2734566af40cd26ed836944e9a5152688cfe"
COMPILED = ["crates", "assets", "third_party", "Cargo.toml", "Cargo.lock"]
SKIPPED = {".git", "target", "__pycache__"}
GNU_NOTICES = {
    "mingw-w64 (CRT, winpthreads)": "/usr/share/doc/mingw-w64-common/copyright",
    "GCC runtime (libgcc, libstdc++; GCC Runtime Library Exception)": "/usr/share/doc/gcc-mingw-w64-base/copyright",
}
# The owner's private plugins: never in the source or in a package.
PRIVATE = ["arrangement-generator", "arrangement_generator"]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def git(*args, text=True):
    return subprocess.run(["git", "-C", ROOT, *args], check=True, capture_output=True, text=text).stdout


class Source:
    """The files to package: Git's HEAD, or the folder when there is no repository."""

    def __init__(self):
        self.head = None
        if (ROOT / ".git").exists():
            self.head = git("rev-parse", "HEAD").strip()
            self.names = [n for n in git("ls-tree", "-r", "-z", "--name-only", "HEAD").split("\0") if n]
        else:
            paths = (p for p in ROOT.rglob("*") if p.is_file())
            self.names = sorted(
                p.relative_to(ROOT).as_posix() for p in paths if not SKIPPED & set(p.relative_to(ROOT).parts)
            )

    def read(self, name):
        return git("show", f"HEAD:{name}", text=False) if self.head else (ROOT / name).read_bytes()

    def write_zip(self, path, prefix):
        if self.head:
            git("archive", "--format=zip", "-9", f"--prefix={prefix}", "-o", str(path), "HEAD")
            return
        with zipfile.ZipFile(path, "x", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            for name in self.names:
                z.writestr(prefix + name, self.read(name))


def check_origin(source, exe_commit):
    """The commit the EXE was built from, after checking that nothing compiled in changed since."""
    if not source.head:
        return "not checked (packaged from a source archive)"
    commit = git("rev-parse", exe_commit or "HEAD").strip()
    changed = [n for n in git("diff", "--name-only", "-z", commit, "HEAD", "--", *COMPILED).split("\0") if n]
    changed = [n for n in changed if n.split("/")[2:3] not in (["tests"], ["examples"]) and not n.endswith("_tests.rs")]
    if changed:
        raise SystemExit(f"The EXE is older than HEAD for: {changed}")
    if git("status", "--porcelain", "--untracked-files=no").strip():
        raise SystemExit("Commit or discard the working changes first: HEAD is what gets packaged.")
    return commit


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("out", type=Path)
    p.add_argument("--exe", type=Path)
    p.add_argument("--exe-commit")
    p.add_argument("--soundfont", type=Path)
    p.add_argument("--receipt", type=Path)
    a = p.parse_args()
    source = Source()
    version = tomllib.loads(source.read("Cargo.toml").decode())["workspace"]["package"]["version"]
    commit = check_origin(source, a.exe_commit)

    defaults = [ROOT / "target" / t / "release/PlumSpirit.exe" for t in ("x86_64-pc-windows-msvc", "x86_64-pc-windows-gnu")]
    exe_path = a.exe or next((d for d in defaults if d.exists()), None)
    if not exe_path:
        p.error("Build PlumSpirit.exe first (see README.md), or name it with --exe.")
    exe = exe_path.read_bytes()
    if exe[:2] != b"MZ" or version.encode("utf-16-le") not in exe:
        p.error(f"{exe_path} is not a PlumSpirit {version} executable.")
    # The mingw-w64 runtime names itself in the image.
    gnu = b"mingw-w64" in exe or b"Mingw-w64" in exe

    private = [n for n in source.names if any(p in n.lower() for p in PRIVATE)]
    if private:
        raise SystemExit(f"Private files must not be packaged: {private}")

    root = f"PlumSpirit v{version} (Windows x64)/"
    files = {"PlumSpirit.exe": exe}
    for name in ["README.md", "CHANGELOG.md", "THIRD_PARTY_NOTICES.md", "THIRD_PARTY_LICENSES.txt", "docs/LUA_API.md"]:
        files[name] = source.read(name)
    examples = "crates/plumspirit/examples-lua/"
    files.update({"examples-lua/" + n.removeprefix(examples): source.read(n) for n in source.names if n.startswith(examples)})
    if gnu:
        notices = [f"{n}\n{'=' * 78}\n{Path(f).read_text(errors='replace')}" for n, f in GNU_NOTICES.items() if Path(f).exists()]
        if len(notices) != len(GNU_NOTICES):
            p.error("The notices of the mingw-w64 and GCC runtimes are missing on this machine.")
        head = "PlumSpirit.exe is linked statically with the runtime libraries below; their notices follow.\n\n"
        files["THIRD_PARTY_NOTICES_WINDOWS_GNU.txt"] = (head + "\n\n".join(notices)).encode()
    else:
        files["MICROSOFT_RUNTIME_NOTICE.txt"] = source.read("MICROSOFT_RUNTIME_NOTICE.txt")
    if a.soundfont:
        data = a.soundfont.read_bytes()
        if sha(data) != SOUNDFONT:
            p.error("This is not the GeneralUser GS SoundFont PlumSpirit is tested with.")
        files["SoundFonts/GeneralUser-GS.sf2"] = data
        files["SoundFonts/GeneralUser-GS-LICENSE.txt"] = source.read("tools/license-texts/GeneralUser-GS-LICENSE.txt")
    started = "not recorded"
    if a.receipt:
        receipt = json.loads(a.receipt.read_text())
        if receipt["exe_sha256"] != sha(exe) or receipt["windows_smoke"]["exit_code"] != 0:
            p.error("The receipt does not belong to this executable, or its start failed.")
        started = receipt["windows_smoke"]
        files["docs/BUILD_RECEIPT.json"] = a.receipt.read_bytes()
    toolchain = "x86_64-pc-windows-" + ("gnu (mingw-w64, static runtime)" if gnu else "msvc (static CRT)")
    files["docs/BUILD_INFO.txt"] = (
        f"PlumSpirit {version}\nsource {source.head or 'source archive'}\nEXE built from {commit}\n"
        f"target {toolchain}\nstart on Windows: {started}\n"
    ).encode()

    a.out.mkdir(parents=True, exist_ok=True)
    win = a.out / f"PlumSpirit-v{version}-win64.zip"
    src = a.out / f"PlumSpirit-source-v{version}.zip"
    if any((a.out / n).exists() for n in (win.name, src.name, "SHA256SUMS.txt", "package.json")):
        p.error("Use an output folder without an existing delivery.")
    with zipfile.ZipFile(win, "x", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for name in sorted(files):
            z.writestr(root + name, files[name])
    source.write_zip(src, f"PlumSpirit-source-v{version}/")
    for path in (win, src):
        with zipfile.ZipFile(path) as z:
            if z.testzip():
                raise SystemExit(f"{path} is damaged.")
    sums = {path.name: sha(path.read_bytes()) for path in (win, src)}
    (a.out / "SHA256SUMS.txt").write_text("".join(f"{v}  {k}\n" for k, v in sums.items()))
    inventory = {n: {"bytes": len(d), "sha256": sha(d)} for n, d in sorted(files.items())}
    record = {
        "version": version, "folder": root.rstrip("/"), "source": source.head, "exe_built_from": commit, "target": toolchain,
        "exe_sha256": sha(exe), "windows_start": started, "archives": sums, "files": inventory,
    }
    (a.out / "package.json").write_text(json.dumps(record, indent=1) + "\n")
    print(json.dumps(sums, indent=1))


if __name__ == "__main__":
    main()
