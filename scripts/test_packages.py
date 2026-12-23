#!/usr/bin/env python3
"""Installs a finished package the way a user does, signs in and removes it again.

  test_packages.py compose <image>    packaging/docker/compose.yml with its own HTTPS
  test_packages.py unraid <image>     the docker command that Unraid makes from the template
  test_packages.py linux <archive>    install.sh, an update and uninstalling, for this user

`compose` uses ports 80 and 8443. `linux` needs systemd and a user without BinDiggity.
Standard library only.
"""
import http.client
import json
import os
import pathlib
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parent.parent
PASSWORD = "correct horse battery staple"
HOST = "bindiggity.test"


def run(*command, **options):
    print("+", *command, flush=True)
    return subprocess.run([str(c) for c in command], check=True, text=True, **options)


def output(*command, **options):
    return run(*command, stdout=subprocess.PIPE, **options).stdout.strip()


def docker_hash(image):
    command = ("docker", "run", "--rm", "-i", "--entrypoint", "/app/bindiggity-app", image, "--hash-password")
    return output(*command, input=PASSWORD + "\n")


def check(connect, authority, origin, sign_in):
    """The interface loads, signing in works, and both sandboxed programs are in use."""

    def ask(method, path, body=None, headers=()):
        connection = connect()
        connection.request(
            method,
            path,
            None if body is None else json.dumps(body),
            {"Host": authority, "Origin": origin, "Content-Type": "application/json", **dict(headers)},
        )
        reply = connection.getresponse()
        data = reply.read()
        connection.close()
        return reply, data

    reply, page = ask("GET", "/")
    assert reply.status == 200 and b"/assets/" in page, (reply.status, page[:200])
    reply, data = ask("GET", "/api/v1/jobs")
    assert reply.status == 401, (reply.status, data)
    path, body = sign_in
    reply, data = ask("POST", path, body)
    assert reply.status == 200, (reply.status, data)
    cookie = {"Cookie": reply.getheader("Set-Cookie").split(";")[0]}
    reply, data = ask("GET", "/api/v1/settings/playback", headers=cookie)
    assert reply.status == 200, (reply.status, data)
    print("video:", json.loads(data)["engine_detail"])
    assert json.loads(data)["engine_detail"].startswith("FFmpeg "), data
    print("ok: interface, sign-in, sandboxed FFmpeg", flush=True)


def wait_healthy(container):
    for _ in range(60):
        state = output("docker", "inspect", "-f", "{{.State.Health.Status}}", container)
        if state == "healthy":
            return
        time.sleep(1)
    run("docker", "logs", container)
    sys.exit("the container did not become healthy")


def compose(image):
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        shutil.copy(ROOT / "packaging/docker/compose.yml", folder)
        (folder / "admin.hash").write_text(docker_hash(image) + "\n")
        example = (ROOT / "packaging/docker/example.env").read_text("utf-8")
        for old, new in {
            "usenet.example.org": HOST,
            "DEDICATED=false": "DEDICATED=true",
            "#COMPOSE_PROFILES": "COMPOSE_PROFILES",
            "#BINDIGGITY_HTTPS_OPTIONS": "BINDIGGITY_HTTPS_OPTIONS",
            "#BINDIGGITY_PUBLIC_PORT": "BINDIGGITY_PUBLIC_PORT",
        }.items():
            assert old in example, old
            example = example.replace(old, new)
        (folder / ".env").write_text(example + f"BINDIGGITY_VERSION={image.rpartition(':')[2]}\n")
        command = ("docker", "compose", "--project-directory", folder, "-p", "bindiggity-test")
        try:
            run(*command, "up", "-d", "--wait", "--wait-timeout", "120")
            for _ in range(30):
                copy = subprocess.run(
                    [*map(str, command), "cp", "https:/data/caddy/pki/authorities/local/root.crt", str(folder)]
                )
                if copy.returncode == 0:
                    break
                time.sleep(1)
            context = ssl.create_default_context(cafile=folder / "root.crt")

            def connect():
                connection = http.client.HTTPSConnection(HOST, 8443, context=context, timeout=30)
                # The test name is not in DNS.
                connection._create_connection = lambda _, *rest: socket.create_connection(("127.0.0.1", 8443), *rest)
                return connection

            authority = f"{HOST}:8443"
            sign_in = ("/api/v1/auth/login", {"password": PASSWORD})
            check(connect, authority, f"https://{authority}", sign_in)
            run(*command, "restart", "bindiggity")
            run(*command, "up", "-d", "--wait", "--wait-timeout", "120")
            check(connect, authority, f"https://{authority}", sign_in)
        except BaseException:
            subprocess.run([*map(str, command), "logs"])
            raise
        finally:
            run(*command, "down", "-v")


def unraid(image):
    template = ET.parse(ROOT / "packaging/unraid/bindiggity.xml").getroot()
    name = "bindiggity-test"
    values = {
        "BINDIGGITY_DEDICATED_HOSTNAME": HOST,
        "BINDIGGITY_HOSTNAME_IS_DEDICATED": "true",
        "BINDIGGITY_ADMIN_PASSWORD_HASH": docker_hash(image),
    }
    folder = pathlib.Path(tempfile.mkdtemp())
    command = ["docker", "run", "-d", "--name", name, "--net", template.findtext("Network")]
    for config in template.iter("Config"):
        target, mode = config.get("Target"), config.get("Mode")
        value = values.pop(target, config.text or "")
        match config.get("Type"):
            case "Path":
                data = folder / "appdata/bindiggity"
                command += ["-v", f"{data}:{target}:{mode}"]
            case "Port":
                port = int(value)
                command += ["-p", f"{port}:{target}/{mode}"]
            case "Variable":
                command += ["-e", f"{target}={value}"]
    assert not values, values
    command += template.findtext("ExtraParams").split()
    owner = "99:100"
    base = output("sed", "-n", "s/^FROM \\(debian.*\\) AS linux-archive/\\1/p", ROOT / "packaging/docker/Dockerfile")

    def as_root(script):
        run("docker", "run", "--rm", "-v", f"{folder}:/f", base, "sh", "-c", script)

    try:
        # Unraid creates a missing folder for nobody:users, readable for everybody.
        as_root(f"mkdir -p /f/appdata/bindiggity && chown {owner} /f/appdata/bindiggity && chmod 777 /f/appdata/bindiggity")
        run(*command, image)
        wait_healthy(name)
        check(
            lambda: http.client.HTTPConnection("127.0.0.1", port, timeout=30),
            HOST,
            f"https://{HOST}",
            ("/api/v1/auth/login", {"password": PASSWORD}),
        )
    finally:
        subprocess.run(["docker", "rm", "-f", name])
        as_root("rm -rf /f/appdata")
        folder.rmdir()


def linux(archive):
    home = pathlib.Path.home()
    config = home / ".config/bindiggity/bindiggity.conf"
    program = home / ".local/lib/bindiggity"
    if config.exists() or program.exists():
        sys.exit("BinDiggity is installed for this user already")
    command = home / ".local/bin/bindiggity"
    with tempfile.TemporaryDirectory(dir=home) as folder:
        folder = pathlib.Path(folder)
        run("tar", "xzf", archive, "-C", folder)
        (source,) = folder.iterdir()
        data = folder / "it's data" / "UsenetData"

        def sign_in(link):
            origin, _, code = link.partition("/#bootstrap=")
            authority = origin.removeprefix("http://")
            check(
                lambda: http.client.HTTPConnection(authority, timeout=30),
                authority,
                origin,
                ("/api/v1/auth/bootstrap", {"nonce": code}),
            )

        try:
            run(source / "install.sh", "--data", data, "--port", "18765")
            sign_in(output(command, "link"))
            marker = (data / ".bindiggity-root.json").read_text()
            sign_in(output(command, "new-link"))
            run(source / "install.sh")
            sign_in(output(command, "link"))
            assert (data / ".bindiggity-root.json").read_text() == marker
            run("systemctl", "--user", "stop", "bindiggity")
            state = output("systemctl", "--user", "show", "-P", "Result", "bindiggity")
            assert state == "success", state
        except BaseException:
            subprocess.run(["journalctl", "--user", "-u", "bindiggity", "--no-pager"])
            raise
        finally:
            run(command, "uninstall")
        assert not program.exists() and not command.is_symlink() and data.is_dir() and config.is_file()
        shutil.rmtree(config.parent)


if __name__ == "__main__":
    tests = {"compose": compose, "unraid": unraid, "linux": linux}
    if len(sys.argv) != 3 or sys.argv[1] not in tests:
        sys.exit(__doc__)
    tests[sys.argv[1]](sys.argv[2])
    print(f"{sys.argv[1]}: passed")
