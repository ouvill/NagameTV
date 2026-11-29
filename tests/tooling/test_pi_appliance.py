"""Validate the Raspberry Pi boot media payload without starting services."""
from contextlib import redirect_stderr
import importlib.util
import io
import json
import os
import select
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
from types import SimpleNamespace
import unittest
from unittest.mock import call, Mock, patch
from xml.etree import ElementTree

try:
    import yaml
except ModuleNotFoundError:
    yaml = None


PAYLOAD = Path(__file__).resolve().parents[2] / "packaging/pi-appliance"
NETWORK_CONFIGS = ("network-config", "network-config.wifi")
RECOVERY_SERVICE = "nagametv-hdmi-audio.service"
RECOVERY_SCRIPT = "hdmi-audio.py"
STOP_SCRIPT = PAYLOAD / "stop-kiosk.py"
WIREPLUMBER_CONF = "50-nagametv-hdmi-only.conf"
PULSE_CONF = "50-nagametv-hdmi-stream.conf"

spec = importlib.util.spec_from_file_location("hdmi_audio", PAYLOAD / RECOVERY_SCRIPT)
hdmi_audio = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hdmi_audio)
spec = importlib.util.spec_from_file_location("stop_kiosk", STOP_SCRIPT)
stop_kiosk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stop_kiosk)


class PiApplianceTests(unittest.TestCase):
    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse appliance YAML")
    def test_seed_configures_key_login_and_runs_the_boot_payload(self):
        source = (PAYLOAD / "user-data").read_text()
        self.assertTrue(source.startswith("#cloud-config\n"))
        seed = yaml.safe_load(source)
        admin, kiosk = seed["users"]
        self.assertIs(seed["ssh_pwauth"], False)
        self.assertIs(seed["disable_root"], True)
        self.assertEqual(admin["ssh_authorized_keys"], ["REPLACE_WITH_YOUR_SSH_PUBLIC_KEY"])
        self.assertTrue(admin["lock_passwd"])
        self.assertTrue(kiosk["lock_passwd"])
        self.assertIn("video", kiosk["groups"])
        # WirePlumber starts before the kiosk session gets the seat ACLs.
        self.assertIn("audio", kiosk["groups"])
        self.assertNotIn("sudo", kiosk)
        files = {item["path"]: item["content"] for item in seed["write_files"]}
        self.assertIn("AuthenticationMethods publickey\n", files["/etc/ssh/sshd_config.d/00-nagametv-appliance.conf"])
        self.assertIn("session required pam_systemd.so\n", files["/etc/pam.d/nagametv-kiosk"])
        for executable, path in seed["runcmd"]:
            self.assertEqual(executable, "/bin/bash")
            self.assertEqual(Path(path).parent, Path("/boot/firmware"))
            self.assertTrue((PAYLOAD / Path(path).name).is_file())
        unit = (PAYLOAD / "nagametv-kiosk.service").read_text()
        self.assertIn(f"User={kiosk['name']}\n", unit)
        self.assertIn("PAMName=nagametv-kiosk\n", unit)

    def test_kiosk_stops_the_viewer_before_cgroup_teardown(self):
        unit = (PAYLOAD / "nagametv-kiosk.service").read_text().splitlines()
        self.assertIn("RuntimeDirectory=nagametv-kiosk", unit)
        self.assertIn("RuntimeDirectoryMode=0700", unit)
        self.assertIn("PAMName=nagametv-kiosk", unit)
        self.assertIn(
            "ExecStop=+/usr/bin/python3 -I /usr/local/lib/nagametv-appliance/stop-kiosk.py $MAINPID",
            unit,
        )
        self.assertIn("TimeoutStopSec=20s", unit)
        self.assertIn("TTYVHangup=no", unit)
        self.assertIn("KillMode=control-group", unit)
        provision = (PAYLOAD / "provision-nagametv.sh").read_text()
        self.assertIn("stop-kiosk.py", provision[:provision.index("done\n")])
        self.assertIn("/usr/local/lib/nagametv-appliance/stop-kiosk.py",
                      provision[:provision.index("systemctl daemon-reload")])

    def test_stop_request_before_pid_publication_prevents_viewer_start(self):
        with tempfile.TemporaryDirectory() as directory:
            env = dict(os.environ, RUNTIME_DIRECTORY=directory, XDG_RUNTIME_DIR=directory,
                       WAYLAND_DISPLAY="unused", LABWC_PID=str(os.getpid()))
            stop_kiosk.stop(Path(directory), os.getpid())
            result = subprocess.run(["/bin/sh", str(PAYLOAD / "start-kiosk")], env=env,
                                    check=True, timeout=5, text=True, capture_output=True)
            self.assertEqual((result.stdout, result.stderr), ("", ""))
            viewer, viewer_started, compositor_started = (
                int(field) for field in (Path(directory) / "viewer.pid").read_text().split()
            )
            self.assertGreater(viewer, 1)
            self.assertGreater(viewer_started, 0)
            self.assertEqual(compositor_started, stop_kiosk.process_identity(os.getpid())[1])

    def test_root_stop_drops_all_privileged_ids_before_accessing_runtime_paths(self):
        operations = Mock()
        account = SimpleNamespace(pw_uid=1200, pw_gid=1300)
        with (patch.object(stop_kiosk.sys, "argv", ["stop-kiosk.py", "123"]),
              patch.dict(os.environ, {"RUNTIME_DIRECTORY": "/run/nagametv-kiosk"}),
              patch.object(stop_kiosk.os, "geteuid", return_value=0),
              patch.object(stop_kiosk.pwd, "getpwnam", return_value=account) as lookup,
              patch.object(stop_kiosk.os, "setgroups", operations.groups),
              patch.object(stop_kiosk.os, "setresgid", operations.gids),
              patch.object(stop_kiosk.os, "setresuid", operations.uids),
              patch.object(stop_kiosk, "stop", operations.stop)):
            self.assertEqual(stop_kiosk.main(), 0)
        lookup.assert_called_once_with("nagametv")
        self.assertEqual(operations.mock_calls, [
            call.groups([]), call.gids(1300, 1300, 1300), call.uids(1200, 1200, 1200),
            call.stop(Path("/run/nagametv-kiosk"), 123),
        ])

    def test_stop_does_not_follow_runtime_symlinks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            victim = root / "outside-runtime"
            runtime = root / "runtime"
            runtime.mkdir()
            (runtime / "stopping").symlink_to(victim)
            (runtime / "viewer.pid").symlink_to(victim)
            with patch.object(stop_kiosk.signal, "pidfd_send_signal") as send:
                with self.assertRaises(OSError):
                    stop_kiosk.stop(runtime, os.getpid())
                send.assert_not_called()
            self.assertFalse(victim.exists())

    @unittest.skipUnless(hasattr(os, "pidfd_open"), "Linux pidfd_open is required")
    def test_stop_helper_waits_for_the_signalled_viewer_and_rejects_a_wrong_parent(self):
        viewer_source = """
import signal
import sys

def stop(*_):
    print("term", flush=True)
    sys.stdin.read(1)
    raise SystemExit(0)

signal.signal(signal.SIGTERM, stop)
print("ready", flush=True)
while True:
    signal.pause()
"""

        def receive(process, line):
            readable, _, _ = select.select([process.stdout], [], [], 5)
            self.assertTrue(readable, f"Viewer did not send {line}")
            self.assertEqual(process.stdout.readline().strip(), line)

        with (
            tempfile.TemporaryDirectory() as directory,
            subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"],
                             stdin=subprocess.PIPE) as wrong_parent,
            subprocess.Popen([sys.executable, "-c", viewer_source], text=True,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE) as viewer,
        ):
            try:
                receive(viewer, "ready")
                pid_file = Path(directory) / "viewer.pid"
                compositor = os.getpid()
                _, viewer_started = stop_kiosk.process_identity(viewer.pid)
                _, compositor_started = stop_kiosk.process_identity(compositor)
                _, wrong_parent_started = stop_kiosk.process_identity(wrong_parent.pid)
                # Exercise the stop operation with real processes under the test UID.
                command = [
                    sys.executable, "-I", "-c",
                    "from pathlib import Path; import runpy, sys; "
                    "runpy.run_path(sys.argv[1])['stop'](Path(sys.argv[2]), int(sys.argv[3]))",
                    str(STOP_SCRIPT), directory,
                ]
                for parent, record, message in [
                    (wrong_parent.pid, (viewer_started, wrong_parent_started),
                     "no longer a child of labwc"),
                    (compositor, (viewer_started + 1, compositor_started), "PID was reused"),
                    (compositor, (viewer_started, compositor_started + 1), "PID was reused"),
                ]:
                    with self.subTest(parent=parent, record=record):
                        pid_file.write_text(f"{viewer.pid} {record[0]} {record[1]}\n")
                        wrong = subprocess.run([*command, str(parent)], text=True,
                                               capture_output=True, timeout=5)
                        self.assertEqual(wrong.returncode, 1)
                        self.assertIn(message, wrong.stderr)
                        self.assertIsNone(viewer.poll())

                pid_file.write_text(f"{viewer.pid} {viewer_started} {compositor_started}\n")
                with subprocess.Popen([*command, str(compositor)],
                                      text=True, stderr=subprocess.PIPE) as stopper:
                    try:
                        receive(viewer, "term")
                        self.assertIsNone(stopper.poll())
                        viewer.stdin.write("x")
                        viewer.stdin.flush()
                        self.assertEqual(viewer.wait(timeout=5), 0)
                        self.assertEqual(stopper.wait(timeout=5), 0, stopper.stderr.read())
                    finally:
                        if stopper.poll() is None:
                            stopper.kill()
            finally:
                if viewer.poll() is None:
                    viewer.kill()

    def test_kiosk_selects_greedyl_at_one_field_per_frame(self):
        unit = (PAYLOAD / "nagametv-kiosk.service").read_text().splitlines()
        self.assertIn("Environment=NAGAMETV_DEINTERLACE=greedyl", unit)
        self.assertIn("Environment=NAGAMETV_DEINTERLACE_FIELDS=one", unit)

    def test_kiosk_composites_instead_of_attempting_direct_scanout(self):
        unit = (PAYLOAD / "nagametv-kiosk.service").read_text().splitlines()
        self.assertIn("Environment=WLR_SCENE_DISABLE_DIRECT_SCANOUT=1", unit)

    @unittest.skipUnless(yaml is not None, "PyYAML is required to parse appliance YAML")
    def test_network_examples_require_the_selected_interface(self):
        wired, wifi = (yaml.safe_load((PAYLOAD / name).read_text()) for name in NETWORK_CONFIGS)
        self.assertEqual(wired, {"version": 2, "ethernets": {"eth0": {"dhcp4": True, "optional": False}}})
        self.assertIs(wifi["ethernets"]["eth0"]["optional"], True)
        wireless = wifi["wifis"]["wlan0"]
        self.assertIs(wireless["dhcp4"], True)
        self.assertIs(wireless["optional"], False)
        self.assertEqual(wireless["access-points"], {
            "REPLACE_WITH_WIFI_SSID": {"password": "REPLACE_WITH_WIFI_PASSWORD"}
        })

    @unittest.skipUnless(shutil.which("cloud-init"), "cloud-init is required for schema validation")
    def test_cloud_init_schemas(self):
        for name in ("user-data", *NETWORK_CONFIGS):
            with self.subTest(name=name):
                kind = "cloud-config" if name == "user-data" else "network-config"
                subprocess.run(["cloud-init", "schema", "--schema-type", kind,
                                "--config-file", str(PAYLOAD / name)], check=True)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is required for unit verification")
    def test_systemd_unit_verifies_in_an_isolated_root(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            units = root / "usr/lib/systemd/system"
            units.mkdir(parents=True)
            unit_names = ("nagametv-kiosk.service", RECOVERY_SERVICE)
            for name in unit_names:
                shutil.copyfile(PAYLOAD / name, units / name)
            for name in ("sysinit", "basic", "shutdown", "multi-user"):
                (units / f"{name}.target").write_text("[Unit]\nDefaultDependencies=no\n")
            # verify checks executable paths in the offline root. It never
            # starts the compositor, changes the VT, or connects to host systemd.
            for name in ("labwc", "chvt", "python3"):
                command = root / "usr/bin" / name
                command.parent.mkdir(parents=True, exist_ok=True)
                command.touch(mode=0o755)
            result = subprocess.run(["systemd-analyze", f"--root={root}", "--man=no",
                                     "--generators=no", "--recursive-errors=yes", "verify", *unit_names],
                                    env=dict(os.environ, SYSTEMD_LOG_LEVEL="warning"),
                                    text=True, capture_output=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(result.stderr, "")

    def test_labwc_config_leaves_fullscreen_to_the_client(self):
        root = ElementTree.parse(PAYLOAD / "labwc-rc.xml").getroot()
        self.assertEqual(root.tag, "labwc_config")
        rules = root.findall("windowRules/windowRule")
        self.assertEqual([rule.attrib for rule in rules],
                         [{"identifier": "*", "serverDecoration": "no"}])
        self.assertEqual(rules[0].findall("action"), [])
        provision = (PAYLOAD / "provision-nagametv.sh").read_text()
        self.assertIn("labwc-rc.xml", provision)
        self.assertIn("/usr/local/lib/nagametv-appliance/labwc/rc.xml", provision)

    def test_optional_connection_example_is_imported_as_the_kiosk_user_before_start(self):
        example = PAYLOAD / "nagametv-connection.toml.example"
        seed = tomllib.loads(example.read_text())
        self.assertEqual(seed, {"server": "http://192.168.1.100:40772"})
        self.assertIn('# epgstation_server = "http://192.168.1.100:8888"', example.read_text())
        provision = (PAYLOAD / "provision-nagametv.sh").read_text()
        self.assertIn('connection="$boot/nagametv-connection.toml"', provision)
        self.assertIn('if [[ -e $connection ]]; then', provision)
        self.assertIn('runuser -u nagametv', provision)
        self.assertIn('--import-connection < "$connection"; then', provision)
        self.assertLess(provision.index('--import-connection'), provision.index('systemctl start --no-block'))
        self.assertIn('fail "Invalid or unreadable $connection', provision)

    def test_payload_shell_syntax(self):
        subprocess.run(["bash", "-n", str(PAYLOAD / "provision-nagametv.sh")], check=True)
        subprocess.run(["sh", "-n", str(PAYLOAD / "start-kiosk")], check=True)

    def test_provision_checks_and_installs_the_audio_payload_before_start(self):
        provision = (PAYLOAD / "provision-nagametv.sh").read_text()
        for name, destination in (
            (RECOVERY_SCRIPT, "/usr/local/lib/nagametv-appliance/"),
            (RECOVERY_SERVICE, "/etc/systemd/system/"),
            (WIREPLUMBER_CONF, "/etc/wireplumber/wireplumber.conf.d/"),
            (PULSE_CONF, "/etc/pipewire/pipewire-pulse.conf.d/"),
        ):
            with self.subTest(name=name):
                self.assertIn(name, provision[:provision.index('done\n')])
                self.assertIn(destination + name, provision[:provision.index('systemctl daemon-reload')])
        kiosk = (PAYLOAD / "nagametv-kiosk.service").read_text()
        service = (PAYLOAD / RECOVERY_SERVICE).read_text()
        self.assertIn(RECOVERY_SERVICE, next(line for line in kiosk.splitlines() if line.startswith("Wants=")))
        self.assertIn("BindsTo=nagametv-kiosk.service\n", service)
        self.assertIn("User=nagametv\n", service)

    @unittest.skipUnless(shutil.which("spa-json-dump"), "spa-json-dump is required to parse audio configuration")
    def test_audio_rules_keep_playback_on_the_recreated_hdmi0_sink(self):
        alsa, pulse = (json.loads(subprocess.check_output(["spa-json-dump", str(PAYLOAD / name)]))
                       for name in (WIREPLUMBER_CONF, PULSE_CONF))
        self.assertIn({
            "matches": [{"api.alsa.card.name": "vc4-hdmi-0", "media.class": "Audio/Sink"}],
            "actions": {"update-props": {"node.name": hdmi_audio.SINK}},
        }, alsa["monitor.alsa.rules"])
        self.assertIn({
            "matches": [{"media.class": "Stream/Output/Audio", "target.object": hdmi_audio.SINK}],
            "actions": {"update-props": {"node.dont-fallback": True, "node.dont-move": True, "node.linger": True}},
        }, pulse["stream.rules"])

    def test_start_kiosk_uses_hdmi_even_after_the_readiness_wait_expires(self):
        for available in (True, False):
            with self.subTest(available=available), tempfile.TemporaryDirectory() as directory:
                commands = Path(directory)
                for name, script in {
                    "wlr-randr": 'exit "$MODE_STATUS"',
                    "timeout": 'shift\nexec "$@"',
                    "pactl": 'echo "$*" >> "$COMMAND_LOG"\n'
                             'echo "No such entity" >&2\nexit "$PULSE_STATUS"',
                    "sleep": 'exit 0',
                    "nagametv": 'printf "%s\\n" "$*" "$PULSE_SERVER" "$PULSE_SINK" "$NAGAMETV_AUDIO_SINK"',
                }.items():
                    command = commands / name
                    command.write_text(f"#!/bin/sh\n{script}\n")
                    command.chmod(0o755)
                (commands / "mv").symlink_to(shutil.which("mv"))
                command_log = commands / "commands.log"
                result = subprocess.run(["/bin/sh", str(PAYLOAD / "start-kiosk")],
                                        env=dict(PATH=directory, XDG_RUNTIME_DIR=directory, RUNTIME_DIRECTORY=directory,
                                                 WAYLAND_DISPLAY="mock", LABWC_PID=str(os.getpid()),
                                                 COMMAND_LOG=str(command_log),
                                                 MODE_STATUS="0" if available else "1",
                                                 PULSE_STATUS="0" if available else "1"),
                                        check=True, text=True, capture_output=True, timeout=5)
                self.assertEqual(result.stdout.splitlines()[-4:],
                                 ["--kiosk", f"unix:{directory}/pulse/native", hdmi_audio.SINK, "pulsesink"])
                self.assertEqual(command_log.read_text().splitlines(),
                                 [f"get-sink-volume {hdmi_audio.SINK}"] * (1 if available else 5))
                if available:
                    self.assertEqual(result.stderr, "")
                else:
                    self.assertIn("could not set the HDMI-A-1 mode", result.stderr)
                    self.assertIn("HDMI0 sink unavailable after startup wait (No such entity)", result.stderr)

    def test_connector_requires_hdmi0_to_be_connected_enabled_and_have_edid(self):
        with tempfile.TemporaryDirectory() as directory:
            drm = Path(directory)
            for name in ("card0-HDMI-A-1", "card0-HDMI-A-2"):
                connector = drm / name
                connector.mkdir()
                (connector / "enabled").write_text("enabled\n")
                (connector / "status").write_text("connected\n")
                (connector / "edid").write_bytes(b"EDID")
            hdmi0 = drm / "card0-HDMI-A-1"
            for field, unavailable, ready in (
                ("status", b"disconnected\n", b"connected\n"),
                ("enabled", b"disabled\n", b"enabled\n"),
                ("edid", b"", b"EDID"),
            ):
                with self.subTest(field=field):
                    (hdmi0 / field).write_bytes(unavailable)
                    self.assertFalse(hdmi_audio.connector_ready(drm))
                    (hdmi0 / field).write_bytes(ready)
                    self.assertTrue(hdmi_audio.connector_ready(drm))

    def test_recovery_is_bounded_until_a_new_hdmi_connection_or_sink(self):
        clock = Mock(return_value=0)
        recovery = hdmi_audio.Recovery(clock)
        with (patch.object(hdmi_audio, "run", return_value='[{"name":"auto_null","index":1}]') as run,
              patch.object(hdmi_audio, "connector_ready", return_value=False) as ready,
              redirect_stderr(io.StringIO()) as journal):
            restart = call("systemctl", "--user", "restart", "wireplumber.service")
            recovery.check()
            ready.return_value = True
            clock.return_value = 2
            recovery.check()
            clock.return_value = 3
            recovery.check()
            self.assertNotIn(restart, run.call_args_list)
            for now, expected in ((4, 1), (9, 1), (10, 2), (16, 3), (22, 3), (100, 3)):
                clock.return_value = now
                recovery.check()
                self.assertEqual(run.call_args_list.count(restart), expected)
            self.assertIn("sink still missing after 3 attempts", journal.getvalue())
            ready.return_value = False
            clock.return_value = 102
            recovery.check()
            ready.return_value = True
            clock.return_value = 104
            recovery.check()
            clock.return_value = 106
            recovery.check()
            self.assertEqual(run.call_args_list.count(restart), 4)

    def test_recovery_selects_and_sets_volume_on_each_new_hdmi_sink(self):
        recovery = hdmi_audio.Recovery()
        with (patch.object(hdmi_audio, "run") as run,
              patch.object(hdmi_audio, "connector_ready") as ready,
              redirect_stderr(io.StringIO()) as journal):
            for index in (42, 42, 55):
                run.return_value = json.dumps([{"name": "auto_null", "index": 1},
                                               {"name": hdmi_audio.SINK, "index": index}])
                recovery.check()
            observe = call("pactl", "--format=json", "list", "sinks")
            default = call("pactl", "set-default-sink", hdmi_audio.SINK)
            self.assertEqual(run.call_args_list, [
                observe, call("pactl", "set-sink-volume", "42", "100%"), default,
                observe,
                observe, call("pactl", "set-sink-volume", "55", "100%"), default,
            ])
            ready.assert_not_called()
            self.assertIn("sink nagametv-hdmi0 is ready", journal.getvalue())

    def test_pulse_connection_failure_is_logged_without_restarting_wireplumber(self):
        error = subprocess.CalledProcessError(1, "pactl", stderr="Connection refused")
        with (patch.object(hdmi_audio, "run", side_effect=error) as run,
              patch.object(hdmi_audio, "connector_ready") as ready,
              patch.dict(os.environ),
              patch.object(hdmi_audio.time, "sleep", side_effect=InterruptedError),
              redirect_stderr(io.StringIO()) as journal):
            with self.assertRaises(InterruptedError):
                hdmi_audio.main()
            run.assert_called_once_with("pactl", "--format=json", "list", "sinks")
            ready.assert_not_called()
            self.assertIn("Connection refused", journal.getvalue())


if __name__ == "__main__":
    unittest.main()
