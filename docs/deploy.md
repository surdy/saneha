# Deploying saneha

saneha runs on quadhost as a Podman Quadlet, fronted by Caddy at
`saneha.clusterfault.com`. Everything the deploy needs lives in this repo: the
[Containerfile](../Containerfile), the workflow that publishes the image, and
the units in [`deploy/`](../deploy).

| | |
|---|---|
| Image | `ghcr.io/surdy/saneha:sha-<short sha>` (public) |
| Host | quadhost, `ssh core@192.168.16.169` |
| Unit | `/etc/containers/systemd/saneha/saneha.container` |
| Volume unit | `/etc/containers/systemd/saneha/saneha-data.volume` |
| Port | container `7343`, published on `127.0.0.1:7343` |
| Database | `/data/saneha.db` on the `systemd-saneha-data` volume |
| Attachments | `/data/attachments/<channel id>/<attachment id>`, on the same volume |
| Name | `saneha.clusterfault.com`, LAN `192.168.16.169`, tailnet `100.81.17.63` |
| Backup | `saneha-backup.timer` nightly at 03:30 UTC, to satyanas |
| Copies | `satyanas:/mnt/pool/container-volumes/saneha/backups`, 14 days |

There is no authentication (ADR-0003), so the server is published on loopback
only and Caddy is the one thing that reaches it. The name must never resolve to
a publicly routable address.

What is running right now is whatever tag the installed unit names:

```sh
ssh core@192.168.16.169 'grep ^Image= /etc/containers/systemd/saneha/saneha.container'
```

## 1. Build and push the image

`.github/workflows/image.yml` builds `linux/amd64` and pushes to GHCR on every
push to `main`, and on manual dispatch. Nothing is built by hand — there is no
podman on the laptops.

```sh
gh workflow run image.yml --repo surdy/saneha        # or just push to main
gh run list --repo surdy/saneha -L 1
```

Each build publishes two tags: `sha-<short sha>`, which is immutable and is what
the unit pins to, and `main`, which moves. Read back the tag you are about to
deploy:

```sh
curl -s -H "Authorization: Bearer $(curl -s \
  'https://ghcr.io/token?scope=repository:surdy/saneha:pull' | jq -r .token)" \
  https://ghcr.io/v2/surdy/saneha/tags/list
```

That asks the registry anonymously, which is also the proof that quadhost can
pull. The `gh api /users/surdy/packages/...` route needs the `read:packages`
scope and 403s under the ordinary `gh` login.

The GHCR package must be public, since quadhost pulls without credentials. A
package is private on first publish; make it public once, at
`https://github.com/users/surdy/packages/container/saneha/settings`.

## 2. Register the DNS name

Once only, and already done for `saneha`. DNS is GitOps through dnscontrol in
`clusterfault/quadhost`; the canonical runbook is
`docs/runbooks/register-subdomain.md` in that repo. In short: add `A("saneha",
QUADHOST_LAN)` to the UniFi block and `A("saneha", QUADHOST_TAILSCALE,
CF_PROXY_OFF)` to the Cloudflare block of `dnscontrol/dnsconfig.js`, both, then
push to `main` — pushing is what applies the records, via a self-hosted runner
on quadhost.

```sh
gh run list --repo clusterfault/quadhost -L 1                     # green?
ssh core@192.168.16.169 'getent hosts saneha.clusterfault.com'    # 192.168.16.169
```

## 3. Install or update the unit

Edit `Image=` in `deploy/saneha.container` to the tag you are deploying, and
commit that bump — on a branch, then merged. The repo copy is the record of
what is deployed, and the drift check at the end of this step only means
something if it is.

The unit no longer names `StopSignal`, so it relies on the server handling
SIGTERM ([issue #15](https://github.com/surdy/saneha/issues/15)): install it
only together with an image built from that fix or later, or every stop stalls
for `TimeoutStopSec` and ends in SIGKILL.

**If the image applies a migration, back up first and keep that copy.** A
migration is a one-way door: once the new server has opened the live database
and raised `user_version`, the old image refuses the file with `NewerSchema`, so
rolling the image back means rolling the database back with it. The only thing
that makes the bump reversible is a copy taken *before* the restart, and kept.

```sh
# 1. BEFORE the restart. This writes /backups/saneha-<date>.db, or
#    /backups/saneha-<date>-<HHMMSS>.db if today's dated name is already taken.
ssh core@192.168.16.169 'sudo systemctl start saneha-backup.service'
ssh core@192.168.16.169 'sudo journalctl -u saneha-backup.service -n 20 --no-pager'

# 2. Immediately, before anything else runs: rename that copy to
#    saneha-pre-<what>-<date>.db. The prune matches only saneha- followed by a
#    digit, so a saneha-pre-* name is exempt and this copy is never aged out.
IMG=$(ssh core@192.168.16.169 \
  'grep ^Image= /etc/containers/systemd/saneha/saneha-backup.container | cut -d= -f2-')
ssh core@192.168.16.169 "sudo podman run --rm --network none --user 0:0 \
  --entrypoint /bin/sh -v systemd-saneha-backups:/backups $IMG -c '
    set -eux
    mv /backups/saneha-<the name step 1 wrote> \
       /backups/saneha-pre-<what>-<date>.db
    ls -la /backups'"
```

`<what>` names the door you are going through — `migration4`, not `deploy` — so
that a year later the name still says which schema the file is. The copy from
the migration-4 deploy is the example, and is still on satyanas:
`/backups/saneha-pre-migration4-2026-09-05.db`, `user_version = 3`, the file
`sha-1ee3300` would be restored onto. That one had to be made by hand, because
the run after it would have overwritten the dated name; the script no longer
does that ([issue #40](https://github.com/surdy/saneha/issues/40)), but the
rename is still the step that says *keep this one*, since a nightly copy ages
out after fourteen days and a rollback copy must not.

Write the resulting path into the PR that bumps `Image=`, under a **Rollback**
heading, with the `user_version` you read back from it. A rollback copy nobody
can name is not one. Then install below, and run the backup once more
afterwards — that second run now leaves a second file rather than replacing the
first.

```sh
scp deploy/saneha.container deploy/saneha-data.volume core@192.168.16.169:/tmp/
ssh core@192.168.16.169 '
  sudo mkdir -p /etc/containers/systemd/saneha &&
  sudo install -m 0644 -o root -g root \
    /tmp/saneha.container /tmp/saneha-data.volume /etc/containers/systemd/saneha/ &&
  sudo systemctl daemon-reload &&
  sudo systemctl restart saneha.service'
```

`install` rather than `mv`: it writes a new inode under `/etc`, which SELinux
labels `etc_t`. A file moved from `/tmp` keeps `user_tmp_t`, and quadhost is
Enforcing.

`daemon-reload` is what regenerates the service from the Quadlet; a plain
restart without it runs the old definition. The volume outlives the unit, so
restarting and re-tagging never touch the database.

The server's own settings go in the same file, as `Environment=` lines under
`[Container]`, and take effect on the same restart. There are two worth
knowing about. `SANEHA_CLOSE_QUIET_AFTER=<days>` asks the server to close any channel
that has been quiet — a transcript, and nobody present — for that many days,
at start and then hourly ([ADR-0011](adr/0011-the-server-may-be-asked-to-close-quiet-channels.md)).
It is off unless the line is there; the unit in the repo sets it to 7, so
changing the number or turning it off is a one-line edit to
`deploy/saneha.container` that goes through this same step. `/health` answers `close_quiet_after_days`
with the number or `null`, which is how to check the running server has it.
`SANEHA_OVERDUE_AFTER=<minutes>` is the other: how long an addressed message
goes unread before it is overdue, 30 when the line is not there
([ADR-0014](adr/0014-overdue-is-a-view-of-the-read-cursors.md)). `/health`
answers it as `overdue_after_minutes`.

```sh
ssh core@192.168.16.169 'systemctl status saneha.service --no-pager'
ssh core@192.168.16.169 'journalctl -u saneha.service -n 30 --no-pager'
```

A stop should be quiet. `resorting to SIGKILL` or `status=137` in that journal
means the container is not taking the stop signal the unit names.

Last, check that the host and the repo have not drifted apart:

```sh
diff <(ssh core@192.168.16.169 sudo cat /etc/containers/systemd/saneha/saneha.container) \
     deploy/saneha.container
```

Caddy notices the container's labels by itself; it needs no restart, and its
configuration is never edited by hand. The first request for a new name waits
on the Let's Encrypt DNS-01 challenge, so give it a few seconds.

## 4. Tag the release

A version is what is deployed ([ADR-0008](adr/0008-a-version-is-what-is-deployed.md)),
so the tag belongs to this deploy and not to a separate occasion. Add the
section to [CHANGELOG.md](../CHANGELOG.md) in the pull request that bumps
`Image=`, and after it merges tag the merge commit.

**`Cargo.toml` is not raised here.** It is raised by the pull request that
changes what the server does, to the version that change will go out under,
because the image this one pins was built before this one existed — so a bump
made here ships as the version before it. That is not hypothetical: 0.3.0 first
went out reporting `0.2.0`, which is the failure ADR-0008's last consequence
now records. Check the version in the image you are about to deploy, not the
one in your working tree:

```sh
# The entrypoint is the binary, so the flag is the whole of the argument.
podman run --rm ghcr.io/surdy/saneha:sha-<short sha> --version
```

Pushing the tag is the whole of it. `release.yml` takes the notes out of
`CHANGELOG.md`, builds an executable for each macOS architecture, and publishes
the release with both and their checksums:

```sh
git checkout main && git pull
git tag -a v0.3.0 -m "saneha 0.3.0"
git push origin v0.3.0
```

It refuses rather than publishes something wrong: no section in the changelog
for that version, or a `Cargo.toml` that disagrees with the tag, and it stops —
before building, so it stops in seconds. That is also the check that the bump
went in the right pull request, which is the mistake 0.3.0 made.

The tag publishes the same image again under `0.3.0` and the moving `0.3`, so a
release is pullable by the number its notes are written against. The unit goes
on pinning the SHA: a version tag is a name somebody could move, and the drift
check below only means something if what the repository says is deployed cannot
have moved under it.

The notes are what the deploy pull request already had to say — what changed,
whether a migration is involved, whether mixed versions are safe. Writing them
into the changelog is the only new work; publishing them is not work at all.

## 5. Verify

From either laptop, on the LAN or the tailnet:

```sh
curl https://saneha.clusterfault.com/health
# {"held_waits":0,"service":"saneha","status":"ok","version":"0.3.0",...}

# The version it reports is the tag you just cut, or the deploy shipped under
# a name that is not its own. These disagreed once, which is why this line is
# here; it cannot be a workflow, because GitHub Actions has no route to
# quadhost.
[ "$(curl -s https://saneha.clusterfault.com/health | \
      python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')" \
  = "$(git describe --tags --abbrev=0 | tr -d v)" ] && echo same || echo DISAGREE

export SANEHA_URL=https://saneha.clusterfault.com
saneha new --purpose "checking the deploy"
saneha list
```

## Durability

`/data/saneha.db` sits on the `systemd-saneha-data` local volume, which is on
`/dev/sda4` — quadhost's single root disk. It is deliberately not on NFS from
satyanas, the way every other stateful service on the host is, because SQLite's
locking is not safe over NFS. v1 has no retention or expiry either, so the live
file is the only *live* copy of every transcript.

What compensates is the nightly backup below: `saneha-backup.timer` fires at
03:30 UTC, takes a `sqlite3 .backup` of the running database, verifies it, and
leaves it on satyanas, where fourteen dated copies are kept. Behind those,
satyanas snapshots the dataset daily and keeps thirty days of snapshots, which
is what survives quadhost deleting the copies. So a disk failure or an FCOS
rebuild costs at most a day. Two things it is not: it is not continuous —
anything written since the last run is gone — and every copy is in the same
house.

Attachments are on the same volume. Their bytes live in
`/data/attachments/<channel id>/<attachment id>`, beside the database rather
than inside it, so a copy of `saneha.db` alone is not a copy of the channel:
the backup below copies that directory too, and a restore that puts back only
the database leaves a transcript naming files that are not there.

The order matters and the backup has it right: the database is copied first and
`attachments/` after it. A file is written and fsynced before the row that
names it exists, and is never modified afterwards, so a database from before a
file is consistent with the files from after it. The other order is not.

An attachment's file is fsynced, its directory is not, and SQLite runs at
`synchronous = NORMAL`, so a power cut can lose a row while leaving its file,
or lose a file that has no row yet. Neither loses an attachment a message
already carries, because a message is written after its files. What is left
over is an orphan file, which the server's hourly sweep removes once it is more
than an hour old.

## Backup and restore

| | |
|---|---|
| Timer | `/etc/systemd/system/saneha-backup.timer`, `03:30` UTC + up to 10m |
| Unit | `/etc/containers/systemd/saneha/saneha-backup.container` |
| Script | `/etc/containers/systemd/saneha/saneha-backup.sh` |
| Volume unit | `/etc/containers/systemd/saneha/saneha-backups.volume` |
| Copies | `satyanas:/mnt/pool/container-volumes/saneha/backups/saneha-YYYY-MM-DD.db`, and `saneha-YYYY-MM-DD-HHMMSS.db` for the second and later run of a day |
| Retention | 14 days, pruned by the same run that writes; `saneha-pre-*` copies are exempt |
| On failure | `/etc/systemd/system/saneha-backup-failed.service`, running `/usr/local/bin/saneha-backup-failed` |
| Snapshots | `pool/container-volumes/saneha`, daily 21:00 `America/Los_Angeles`, kept 30 days |

quadhost has no `sqlite3`, and the copy must be taken with SQLite's online
backup API rather than `cp` — a `cp` of a database in WAL mode that is being
written to copies a torn file. So the run is a one-shot container built on a
digest-pinned Alpine image that does have `sqlite3`, with the live volume
mounted read-only at `/data` and the NFS volume at `/backups`. It backs up,
turns the copy back to rollback journalling so it is one self-contained file,
runs `PRAGMA integrity_check` on it, copies `/data/attachments` if that
directory exists, and prunes copies older than fourteen days. Anything that
goes wrong exits non-zero, and the unit fails.

**A copy is never overwritten.** The first run of a day writes
`saneha-YYYY-MM-DD.db`; if that name is already taken, the run writes
`saneha-YYYY-MM-DD-HHMMSS.db` instead — same date, plus the UTC time it started,
so a second run of `2026-09-05` lands on `saneha-2026-09-05-032747.db`. Two runs
on one day therefore leave two files. This matters because two runs on one day
are not unusual: a schema-changing deploy takes one before the restart and one
after, and until [issue
#40](https://github.com/surdy/saneha/issues/40) the second destroyed the first.
If even the timestamped name exists, the run fails rather than writing over it.

The prune matches both shapes, so both age out after fourteen days. It matches
neither `saneha-pre-restore-*` nor `saneha-pre-<what>-<date>.db`: both globs
begin `saneha-` followed by a digit, and `p` is not a digit. Copies named that
way are kept until someone deletes them by hand.

Reading a WAL database from a read-only mount is the fiddly part, and it is
worth knowing which case you are in before believing a failure:

- **`-wal` and `-shm` both on the volume** — the server is running, or was
  killed. SQLite builds the wal-index in heap memory from the `-shm` and reads
  through the WAL. This is the normal nightly case, and it works.
- **Neither on the volume** — the database was closed cleanly, which is exactly
  what `systemctl stop saneha.service` leaves behind. The header still says WAL,
  so an ordinary open tries to create the `-wal` and fails with `unable to open
  database file`. The script opens `file:/data/saneha.db?immutable=1` in this
  case instead, and throws the copy away if a `-wal` appeared while it worked —
  `immutable=1` against a database that does have a WAL reads the file and
  ignores the WAL, so it would come back silently stale.
- **One of the two, not both** — nothing read-only can do anything with that.
  It fails, correctly. Starting `saneha.service` resolves the WAL and the next
  run succeeds.

The attachment copy is additive, and exempt from the fourteen-day retention:
nothing is deleted from `/backups/attachments` when it disappears from the live
tree, because a database copy from ten days ago still points at attachments
deleted since. The restore below does not put attachments back either — copy
them by hand if you need them.

On satyanas the copies live in their own dataset, `pool/container-volumes/saneha`,
exported over NFS to `192.168.16.169` only, `maproot=root` — the same shape as
every other container volume there.

### Install it

Once. The units are in [`deploy/`](../deploy) like the server's.

```sh
scp deploy/saneha-backup.container deploy/saneha-backups.volume \
    deploy/saneha-backup.sh deploy/saneha-backup.timer \
    deploy/saneha-backup-failed.service deploy/saneha-backup-failed.sh \
    core@192.168.16.169:/tmp/
ssh core@192.168.16.169 '
  sudo install -m 0644 -o root -g root \
    /tmp/saneha-backup.container /tmp/saneha-backups.volume \
    /etc/containers/systemd/saneha/ &&
  sudo install -m 0755 -o root -g root /tmp/saneha-backup.sh \
    /etc/containers/systemd/saneha/ &&
  sudo install -m 0644 -o root -g root \
    /tmp/saneha-backup.timer /tmp/saneha-backup-failed.service \
    /etc/systemd/system/ &&
  sudo install -m 0755 -o root -g root /tmp/saneha-backup-failed.sh \
    /usr/local/bin/saneha-backup-failed &&
  sudo systemctl daemon-reload &&
  sudo systemctl enable --now saneha-backup.timer'
```

The timer is a plain systemd unit and goes under `/etc/systemd/system`, not
under `/etc/containers/systemd`: Quadlet generates no timers. It fires
`saneha-backup.service`, which Quadlet does generate, from the `.container`
file. `saneha-backup-failed.service` is a plain unit for a different reason: it
runs a script on the host, not a container, because podman or the NFS mount may
be exactly what is broken when it runs. Nothing enables it — the `OnFailure=` in
`saneha-backup.container` is the only thing that starts it, and `systemctl show
saneha-backup.service -p OnFailure` is how you check the wiring survived.

The script goes to `/usr/local/bin` (`/var/usrlocal/bin` on FCOS), which is
labelled `bin_t`, so systemd can execute it under Enforcing with no drop-in and
no `restorecon`.

### Check the last run

```sh
ssh core@192.168.16.169 'systemctl list-timers saneha-backup.timer --no-pager'
ssh core@192.168.16.169 'systemctl status saneha-backup.service --no-pager'
ssh core@192.168.16.169 'sudo journalctl -u saneha-backup.service -n 20 --no-pager'
```

Not something to remember to do: a failed run says so itself, in the journal and
in the `ops` channel. See "When a backup fails" below for what that looks like
and how much of it is proven.

A good run says `wrote /backups/saneha-<date>.db, <n> bytes, integrity_check ok`
and then lists what is on satyanas. A bad one leaves the unit failed, so it also
shows up in `systemctl --failed` — which is the point of the checks in the
script. Or ask satyanas directly:

```sh
ssh admin@satyanas 'ls -la /mnt/pool/container-volumes/saneha/backups/'
```

To run one now, out of band: `sudo systemctl start saneha-backup.service`.

### When a backup fails

`saneha-backup.container` carries `OnFailure=saneha-backup-failed.service`, so a
failed run starts the reporter and the reporter does two things, in this order:

1. `logger -p user.err` — the failure is in the host's own journal before
   anything that can fail has been tried. This is the half that still works when
   saneha is down, DNS is wrong, or the server is the thing that broke.
2. Posts into the `ops` channel on `https://saneha.clusterfault.com` as
   `backup@quadhost`: `@all saneha backup failed on quadhost: see journalctl -u
   saneha-backup`, followed by the last fifteen journal lines of the failed run.
   It creates the channel and joins the identity first if they are not there, so
   the first failure this host ever reports needs nothing set up by hand.

If the server refuses any of that, the reporter says which request got which
status and exits non-zero — so a delivery that did not happen leaves a second
failed unit rather than nothing at all. It has no `OnFailure=` of its own: a
reporter reporting its own failure to the server that just refused it is a loop.

The journal tail travels inside a code fence. That is not formatting: the server
reads every `@word` in a body as a recipient and refuses the whole message when
one of them names nobody, so an unfenced ` @foo` in a mount error would throw
away the only notification the failure gets. Fenced blocks address nobody, and
the `@all` in the headline sits outside the fence where it still counts.

```sh
ssh core@192.168.16.169 'sudo journalctl -t saneha-backup-failed -n 20 --no-pager'
ssh core@192.168.16.169 'sudo systemctl start saneha-backup-failed.service'   # by hand
saneha read ops
```

**Join `ops` from your laptop, once.** `@all` means every participant in the
channel and nothing more, and the only participant is `backup@quadhost` — so
until a person is on the roster, the failure is addressed to the machine that
sent it. `saneha read ops` needs that join too: reading is something a
participant does.

```sh
export SANEHA_URL=https://saneha.clusterfault.com
saneha join ops --as surdy     # once per laptop; a resume is free after that
saneha read ops
saneha wait ops                # optional, and the actual point: be told, not check
```

**All of this is proven, as of the `sha-1ee3300` deploy ([issue
#25](https://github.com/surdy/saneha/issues/25)).** On quadhost: the
`OnFailure=` wiring fires (`systemctl show saneha-backup.service -p OnFailure`,
and a throwaway unit made to fail on purpose was watched starting it — the real
backup unit was not touched to test this), the `user.err` line reaches the
journal, the channel is created (`201`, then `409` on the run after), the
identity joins (`201`, then `200`), and the message posts (`201`), with the unit
exiting 0. A hand-started run was read back out of `ops` from a laptop.

### Snapshots on satyanas

The copies are written over NFS by a container running as root, onto an export
with `maproot=root`. That is the same shape as every other container volume on
satyanas and is fine for what it is, but it means anything running as root on
quadhost — a mistake in `saneha-backup.sh`, or ransomware that got onto the host
— can delete all fourteen copies of a database that has no other backup.

A periodic ZFS snapshot task closes that. Snapshots live on satyanas, are
read-only, and are not writable or reachable through the NFS export (`snapdir`
is `hidden`, and a snapshot cannot be destroyed by an NFS client at all).
Deleting every copy over NFS leaves every one of them in yesterday's snapshot.

| | |
|---|---|
| Dataset | `pool/container-volumes/saneha`, `recursive: false` |
| Schedule | daily at 21:00 `America/Los_Angeles` — 04:00 UTC, half an hour after the 03:30 UTC backup |
| Retention | 30 days |
| Naming | `auto-%Y-%m-%d_%H-%M` |

**The two names disagree by a day, and neither is wrong.** Snapshots are named
in satyanas' own time zone and the copies inside them are stamped in UTC by
`date -u`, so `auto-2026-09-04_21-00` was taken at 04:00 UTC on the 5th and the
newest copy in it is `saneha-2026-09-05.db`. Read the snapshot name as "the
evening of", and check what is in one rather than inferring it. Nor is every
snapshot guaranteed to hold that night's copy: the timer is `Persistent=`, so a
run missed while quadhost was down happens at the next boot and lands in
whichever snapshot comes after it.

It is a TrueNAS periodic snapshot task, so it is managed there and not from this
repo — Storage → Snapshots → Periodic Snapshot Tasks, or:

```sh
ssh admin@satyanas 'midclt call pool.snapshottask.query'          # the task and its last run
ssh admin@satyanas 'zfs list -t snapshot -r pool/container-volumes/saneha'
ssh admin@satyanas 'midclt call pool.snapshottask.run 1'          # take one now
```

Getting something back out of a snapshot, easiest first:

```sh
# 1. One file, read straight out of the snapshot. Nothing is mounted, nothing
#    changes, and this is what you want almost every time.
ssh admin@satyanas 'ls /mnt/pool/container-volumes/saneha/.zfs/snapshot/'
ssh admin@satyanas 'ls /mnt/pool/container-volumes/saneha/.zfs/snapshot/auto-2026-09-04_21-00/backups/'
ssh admin@satyanas '
  cp /mnt/pool/container-volumes/saneha/.zfs/snapshot/auto-2026-09-04_21-00/backups/saneha-2026-09-05.db \
     /mnt/pool/container-volumes/saneha/backups/'
# then restore it below, as if the nightly run had written it

# 2. The whole dataset as it was, side by side with the live one. Use this to
#    compare, or when you want several files back.
ssh admin@satyanas '
  zfs clone pool/container-volumes/saneha@auto-2026-09-04_21-00 \
            pool/container-volumes/saneha-recover
  ls /mnt/pool/container-volumes/saneha-recover/backups'
# and when finished with it — a clone holds its snapshot alive until it is gone
ssh admin@satyanas 'zfs destroy pool/container-volumes/saneha-recover'
```

Rolling the dataset back is the last resort, not the first:

```sh
ssh admin@satyanas 'zfs rollback -r pool/container-volumes/saneha@auto-2026-09-04_21-00'
```

`zfs rollback` **destroys every snapshot and every file newer than the one named**,
including copies taken since. It is right only when everything written after that
snapshot is known to be wrong — a bulk deletion, or an encrypted share. If you
want one database back, use the `cp` above; the copies are self-contained files
and nothing needs the dataset to move.

### Restore

This puts a copy back over the live database. It stops the server; run it
knowing that.

The copies are on an NFS volume that is only mounted while a container using it
runs, so there is no stable host path to `cp` from — the copy back happens
inside a throwaway container that mounts both volumes.

```sh
ssh core@192.168.16.169
IMG=$(grep ^Image= /etc/containers/systemd/saneha/saneha-backup.container | cut -d= -f2-)

# 1. What is there.
sudo podman run --rm --network none --user 0:0 --entrypoint /bin/sh \
  -v systemd-saneha-backups:/backups "$IMG" -c 'ls -la /backups'

# 2. Stop the server. It must not be holding the file you are replacing.
sudo systemctl stop saneha.service

# 3. Keep what is there now. Restoring the wrong date is a normal mistake, and
#    without this the live database is gone before you notice you made it.
sudo podman run --rm --network none --user 0:0 --entrypoint /bin/sh \
  -v systemd-saneha-backups:/backups \
  -v systemd-saneha-data:/data \
  "$IMG" -c '
    set -eux
    keep=/backups/saneha-pre-restore-$(date -u +%FT%H%M)
    cp /data/saneha.db "$keep.db"
    [ -e /data/saneha.db-wal ] && cp /data/saneha.db-wal "$keep.db-wal" || true
    ls -la /backups'

# 4. Put the chosen copy back. The -wal and -shm belong to the database being
#    replaced; left behind, SQLite would replay them over the copy.
sudo podman run --rm --network none --user 0:0 --entrypoint /bin/sh \
  -v systemd-saneha-backups:/backups \
  -v systemd-saneha-data:/data \
  "$IMG" -c '
    set -eux
    cp /backups/saneha-YYYY-MM-DD.db /data/saneha.db
    rm -f /data/saneha.db-wal /data/saneha.db-shm
    chown 10001:10001 /data/saneha.db'

# 5. Start it and look.
sudo systemctl start saneha.service
curl https://saneha.clusterfault.com/channels
```

The `saneha-pre-restore-*` copies are named differently from the nightly ones on
purpose: the prune only matches `saneha-YYYY-MM-DD.db` and
`saneha-YYYY-MM-DD-HHMMSS.db`, so nothing ages them out from under you. Delete
them by hand once the restore has proved itself.

Files written on the volume from inside a container come out labelled
`container_file_t`, so nothing needs `restorecon` afterwards. The copy is in
rollback mode, so it is one file and reads fine anywhere, including from a `:ro`
mount; the server puts it back into WAL when it opens it.

### The drill

Run this instead when you want to know the backups are restorable without
touching the live one. It is the same procedure against a scratch volume, and
it ends by letting the real server image open what it restored.

```sh
IMG=docker.io/keinos/sqlite3@sha256:a5610a155a8c9007f2050120406a0abcffab246570d6ac1ffe370f5f23e14dc1
sudo podman volume create saneha-restore-drill

# The live volume's directory is already owned by 10001; a fresh one is not.
sudo podman run --rm --network none --user 0:0 --entrypoint /bin/sh \
  -v systemd-saneha-backups:/backups -v saneha-restore-drill:/data "$IMG" -c '
    set -eux
    chown 10001:10001 /data
    cp /backups/saneha-YYYY-MM-DD.db /data/saneha.db
    rm -f /data/saneha.db-wal /data/saneha.db-shm
    chown 10001:10001 /data/saneha.db'

sudo podman run --rm --network none --user 10001:10001 --entrypoint /bin/sh \
  -v saneha-restore-drill:/data "$IMG" -c '
    sqlite3 /data/saneha.db "PRAGMA integrity_check;"
    sqlite3 -header -column /data/saneha.db "select id, name, purpose, state from channels;"'

# The real server, on the restored copy, with no network and no published port.
sudo podman run -d --rm --name saneha-restore-drill --network none \
  --user 10001:10001 -v saneha-restore-drill:/data \
  "$(grep ^Image= /etc/containers/systemd/saneha/saneha.container | cut -d= -f2-)" serve
sudo podman exec saneha-restore-drill curl -s http://127.0.0.1:7343/channels

sudo podman stop -t 5 saneha-restore-drill
sudo podman volume rm saneha-restore-drill
```

## Installing the binary on a laptop

The laptops run the same binary as a client. Each release carries a built one
for both macOS architectures, so installing it needs no Rust toolchain and no
clone:

```sh
TAG=v0.3.0
curl -fsSLO "https://github.com/surdy/saneha/releases/download/$TAG/saneha-$TAG-$(uname -m | sed s/arm64/aarch64/)-apple-darwin.tar.gz"
curl -fsSLO "https://github.com/surdy/saneha/releases/download/$TAG/SHA256SUMS"
shasum -a 256 -c --ignore-missing SHA256SUMS      # check it before running it
tar -xzf saneha-$TAG-*.tar.gz -C ~/.cargo/bin     # or anywhere on PATH
saneha init --url https://saneha.clusterfault.com
```

`uname -m` says `arm64` where the target triple says `aarch64`, which is what
the `sed` is for. Nothing is signed or notarised, so a Mac may refuse a
downloaded executable depending on how it arrived; `curl` does not mark it the
way a browser does, and `xattr -d com.apple.quarantine` is the way out if one
ever does.

Building it instead stays available and needs no clone either, since the
repository is public:

```sh
cargo install --git https://github.com/surdy/saneha --tag v0.3.0
```

Upgrading later is the same again with a newer tag, and then `saneha init` —
which is a no-op unless the pointer moved, and says so. Nothing else carries
over from release to release: the saved address stays, and `init` without
`--url` leaves it alone. Since 0.9.0 it also adds Claude Code's hooks, unless
`saneha init --no-hooks` was run there.

You will be told when there is a release to install. `saneha join` compares this
binary's version against the one the server reports on `/health` and says so
when the server is newer, which since
[ADR-0008](adr/0008-a-version-is-what-is-deployed.md) means a release this
machine has not got. It says nothing in the other direction, because a binary
built from `main` between deploys is ahead of the server on purpose.

**It cannot tell a machine that is behind by more than the check itself.** The
comparison shipped in 0.4.0, so a binary older than that does not make it — it
says nothing at all, however far behind it is. Watched happening: a 0.3.0
binary against the 0.4.0 server joined in silence, because 0.3.0 was tagged
eleven days before the check was written. Every machine therefore needs one
update it was not told about, and reports for itself from then on. If a laptop
has been quiet for a while, check `saneha --version` against `/health` by hand
rather than reading its silence as agreement.

`init` writes the address to `~/.config/saneha/config.json` and points every
harness on the machine at this binary, which is the whole of the first-run
step. Do not put an `export` in the shell profile instead: a harness runs each
command in a fresh non-interactive shell that may never read one, which is the
failure [ADR-0007](adr/0007-the-binary-resolves-the-server.md) exists to
remove. `SANEHA_URL` still wins where it is set, so a one-off against another
server stays `SANEHA_URL=http://localhost:7343 saneha …`.

## When something is wrong

- **502 from Caddy** — the container is down or not listening. Check
  `systemctl status saneha.service`, then
  `ssh core@192.168.16.169 'curl -s localhost:7343/health'`.
- **Name does not resolve** — the dnscontrol run is red or was never pushed. See
  step 2; do not add records by hand in UniFi or Cloudflare.
- **`podman pull` denied on quadhost** — the GHCR package went private. See
  step 1.
- **`saneha-backup.service` failed** — read
  `journalctl -u saneha-backup.service`. `unable to open database file` means
  the volume has one of `-wal`/`-shm` but not both, which nothing read-only can
  read through; starting `saneha.service` resolves the WAL and the next run
  succeeds. (A cleanly stopped server, which leaves neither file, is handled —
  see the WAL cases above.) A mount error instead means satyanas or the export is
  unreachable — check the share is still there with
  `ssh admin@satyanas 'midclt call sharing.nfs.query'`, and that it still lists
  `192.168.16.169` as a permitted host.
- **`saneha-backup-failed.service` failed** — the backup failed *and* the report
  did not get through. The failure itself is still in the journal
  (`journalctl -t saneha-backup-failed`), along with the status the server gave
  each request. A `404` on `/channels/ops/participants` or
  `/channels/ops/messages` means the `ops` channel or the participant is gone;
  anything else means the server is down or the channel was closed.
- **Certificate errors** — Caddy needs `CLOUDFLARE_API_TOKEN`, which lives in
  its own environment file on quadhost. The label in the unit references it as
  `{$$CLOUDFLARE_API_TOKEN}`; the double `$` is intentional, because Podman
  eats a single one.
