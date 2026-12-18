# Service files

`./lookingglass install` renders one of these templates and starts it. Nothing in this directory needs root, except
the manual steps below.

| File | Becomes | Used by |
| --- | --- | --- |
| `dev.eddie.lookingglass.plist.in` | `~/Library/LaunchAgents/dev.eddie.lookingglass.plist` | macOS, automatic |
| `lookingglass.service.in` | `~/.config/systemd/user/lookingglass.service` | Linux, automatic |
| `dev.eddie.lookingglass.daemon.plist.in` | `/Library/LaunchDaemons/dev.eddie.lookingglass.plist` | macOS, by hand |

Both automatic units run `lookingglass serve` from this checkout and restart it whenever it exits. On macOS the log
is `~/Library/Logs/lookingglass/lookingglass.log` (moved aside to `.log.1` above 5 MB, at the next start); on Linux it
is the user journal. `./lookingglass logs` shows either.

A checkout that moves needs `./lookingglass install` again: the units hold absolute paths.

## macOS: serving with nobody logged in

A LaunchAgent runs only while its user has a GUI login session. After a reboot the portal is down until that user
logs in at the console; SSH does not count. Pick one of two fixes.

### Option 1: automatic login (no root files)

System Settings, Users & Groups, "Automatically log in as": the user that owns the checkout. FileVault must be off
for this to be offered, so it only suits a box whose disk does not need unlocking at boot. Nothing else changes: the
LaunchAgent starts at boot with the login.

### Option 2: a LaunchDaemon (manual, needs sudo)

The daemon starts at boot, before any login, and runs as the same user. The scripts never do this; these are the
steps.

```sh
cd /path/to/lookingglass

# 1. Stop and remove the LaunchAgent, or two copies fight over the socket.
./lookingglass stop
rm -f ~/Library/LaunchAgents/dev.eddie.lookingglass.plist

# 2. Render the daemon plist for this checkout and this user, and check it. Into the checkout's own .run/, never
#    /tmp: there another local user could replace the file before root copies it.
mkdir -p .run
sh -c 'LG_ROOT=$PWD; . lib/util.sh; . lib/service.sh; lg_service_render .run/dev.eddie.lookingglass.daemon.plist daemon'
plutil -lint .run/dev.eddie.lookingglass.daemon.plist

# 3. Install and start it.
sudo cp .run/dev.eddie.lookingglass.daemon.plist /Library/LaunchDaemons/dev.eddie.lookingglass.plist
sudo chown root:wheel /Library/LaunchDaemons/dev.eddie.lookingglass.plist
sudo chmod 644 /Library/LaunchDaemons/dev.eddie.lookingglass.plist
sudo launchctl bootstrap system /Library/LaunchDaemons/dev.eddie.lookingglass.plist

# 4. Verify.
./lookingglass doctor
```

Afterwards:

```sh
launchctl print system/dev.eddie.lookingglass                # state and pid (no sudo needed to read)
sudo launchctl kickstart -k system/dev.eddie.lookingglass    # restart, for example after git pull
sudo launchctl bootout system/dev.eddie.lookingglass         # stop
sudo rm /Library/LaunchDaemons/dev.eddie.lookingglass.plist  # uninstall, after the bootout
```

While the daemon is loaded, `status` and `doctor` report it, `start`, `stop` and `restart` refuse and point here, and
`install` leaves the service alone instead of adding a LaunchAgent beside it. The daemon plist is the agent plist
plus `UserName` and a `USER` variable; `HOME` is set explicitly because a daemon does not inherit one.

### Folders macOS protects (TCC)

A background job cannot answer a privacy prompt. If `VAULT_PATH` is under `~/Documents`, `~/Desktop`, `~/Downloads`,
iCloud Drive, or on a removable or network volume, the notes build gets "Operation not permitted" from the service
even though the same command works in Terminal. Keep the vault somewhere plain such as `~/vault`. The alternative is
granting Full Disk Access to `/bin/sh`, which hands it to every script on the box.

The sign of it: `doctor` says the vault is readable (it runs in your shell) and warns that the last notes build
failed, and `.run/build/notes.log` has the "Operation not permitted" line. This was not reproduced while building
v1; it is how macOS is documented to behave.

## Linux: lingering

A systemd user unit lives in the user's own service manager, which starts at the first login and stops at the last
logout. Lingering keeps it running from boot. The installer tries to switch it on without root and checks the result;
whether that is allowed depends on the distribution's polkit rules. If it could not, it prints this step:

```sh
sudo loginctl enable-linger "$USER"
loginctl show-user "$USER" -p Linger     # Linger=yes
```

`doctor` warns while lingering is off.

If `install` says it cannot reach the user manager (seen under `su`, cron and some containers), log in as the user
over SSH or at the console, or set `XDG_RUNTIME_DIR=/run/user/$(id -u)`, and run it again.

## Not verified

The Linux unit and the lingering steps were written from the systemd documentation and exercised only against
stand-ins for `systemctl` and `loginctl`. The LaunchDaemon steps were not run (they need sudo); the daemon plist
passes `plutil -lint`.
