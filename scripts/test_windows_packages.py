#!/usr/bin/env python3
"""Installs, updates and removes the finished Windows packages the way a user does.

  test_windows_packages.py <folder with setup.exe and portable.zip>

Needs Windows and a user without BinDiggity, because it writes to the usual places of that user.
Standard library only.
"""
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import winreg
import zipfile

CURRENT_VERSION = r"Software\Microsoft\Windows\CurrentVersion"
UNINSTALL = CURRENT_VERSION + r"\Uninstall\BinDiggity"
RUN = CURRENT_VERSION + r"\Run"
SANDBOX = pathlib.Path(os.environ["LOCALAPPDATA"], "Packages", "BinDiggity.MediaWorker")
START_MENU = pathlib.Path(os.environ["APPDATA"], r"Microsoft\Windows\Start Menu\Programs\BinDiggity.lnk")


def run(*command, **options):
    print("+", *command, flush=True)
    # One string goes to Windows as it is.
    command = command[0] if isinstance(command[0], str) else [str(c) for c in command]
    return subprocess.run(command, timeout=300, **options)


def registry(key, name):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as handle:
            return winreg.QueryValueEx(handle, name)[0]
    except FileNotFoundError:
        return None


def wait_for(what, condition):
    end = time.monotonic() + 60
    while not condition():
        assert time.monotonic() < end, f"timed out: {what}"
        time.sleep(0.5)


def self_check(folder):
    # Nothing on the PATH but Windows, so that every part has to come from the package.
    system = os.environ["SystemRoot"]
    environment = {**os.environ, "PATH": rf"{system}\System32;{system}"}
    for name in ("BinDiggity.exe", "bindiggity-app.exe"):
        done = run(folder / name, "--self-check", env=environment, capture_output=True, text=True)
        print(done.stdout, done.stderr, flush=True)
        assert done.returncode == 0 and "ok: sandboxed FFmpeg" in done.stdout, name


def main():
    packages = pathlib.Path(sys.argv[1]).resolve()
    (setup,) = packages.glob("*-windows-x64-setup.exe")
    (portable,) = packages.glob("*-windows-x64-portable.zip")
    assert registry(UNINSTALL, "DisplayVersion") is None, "BinDiggity is installed for this user"
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as temporary:
        temporary = pathlib.Path(temporary).resolve()
        with zipfile.ZipFile(portable) as archive:
            archive.extractall(temporary)
        self_check(temporary / portable.stem)

        folder = temporary / "Program folder é"
        # /D= has to be last and without quotes, so the command is one string.
        install = f'"{setup}" /S /D={folder}'
        assert run(install).returncode == 0
        self_check(folder)
        assert START_MENU.is_file()
        assert registry(UNINSTALL, "InstallLocation") == str(folder)
        assert registry(RUN, "BinDiggity") is None

        # An update closes the running application, drops old files and keeps the user's choices.
        (folder / "ui" / "old.js").write_text("old")
        with winreg.CreateKey(winreg.HKEY_CURRENT_USER, RUN) as handle:
            winreg.SetValueEx(handle, "BinDiggity", 0, winreg.REG_SZ, "earlier")
        data = folder / "UsenetData"
        os.environ["BINDIGGITY_DATA_ROOT"] = str(data)
        application = subprocess.Popen([str(folder / "BinDiggity.exe"), "--background"])
        wait_for("the application starts", (data / "config" / "shell.json").is_file)
        assert run(install).returncode == 0
        assert application.wait(timeout=60) == 0
        assert not (folder / "ui" / "old.js").exists()
        assert registry(RUN, "BinDiggity") == f'"{folder}\\BinDiggity.exe" --background'

        # The uninstaller goes on in a copy of itself, so its end is not the end of the work.
        assert SANDBOX.is_dir()
        assert run(folder / "uninstall.exe", "/S").returncode == 0
        wait_for("the entry is removed", lambda: registry(UNINSTALL, "DisplayVersion") is None)
        wait_for("the sandbox is removed", lambda: not SANDBOX.exists())
        assert not START_MENU.exists() and registry(RUN, "BinDiggity") is None
        assert [path.name for path in folder.iterdir()] == ["UsenetData"], list(folder.iterdir())
        assert any((data / "catalog").iterdir())
    print("The Windows packages work.")


if __name__ == "__main__":
    main()
