"""This computer's address on Tailscale: the only one, besides localhost, the page is served on."""

import json
import os
import subprocess

COMMANDS = (
    "tailscale",
    "/usr/local/bin/tailscale",
    "/opt/homebrew/bin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
)


class PrivateAddress:
    def __init__(self, ip, names):
        self.ip = ip
        self.names = names


def find_private_address():
    """The PrivateAddress, or None if Tailscale isn't here or isn't connected."""
    for command in COMMANDS:
        try:
            # The program inside the Mac app opens a window unless told it is used as a command
            told = subprocess.run(
                [command, "status", "--json", "--peers=false"],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                timeout=5,
                env=dict(os.environ, TAILSCALE_BE_CLI="1"),
            )
            status = json.loads(told.stdout)
        except (OSError, ValueError, subprocess.TimeoutExpired):
            continue
        if status.get("BackendState") != "Running":
            return None
        this = status.get("Self") or {}
        ips = [ip for ip in this.get("TailscaleIPs") or [] if ":" not in ip]
        if not ips:
            return None
        name = (this.get("DNSName") or "").rstrip(".").lower()
        return PrivateAddress(ips[0], [n for n in (name, name.split(".")[0]) if n])
    return None
