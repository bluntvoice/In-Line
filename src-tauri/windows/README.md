# Windows installer safety

`installer.nsi` is the Tauri CLI **2.11.4** upstream template, from
https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.11.4/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi
(Tauri MIT/Apache-2.0). Retain its upstream structure and Chinese font hook.
The build check deliberately rejects a CLI version change until this template is reviewed.

P2-C changes are limited to the installation lifecycle:

- Remove calls to name-based GUI process termination and the MCP `taskkill` hook.
- Upgrade/repair in place; never execute an older uninstaller. MSI migration,
  unsupported legacy main-binary names and disallowed downgrades stop explicitly.
- Stage GUI, MCP, CLI, WebView2Loader.dll and the generated uninstaller in the
  private NSIS plugins directory before touching any target program.
- Run the finite `install-guard.ps1` / `InstallGuard.cs` transaction using built-in
  Windows PowerShell. No additional installed binary, service or resident proxy.
- Acquire every target with read/write/delete access and **no sharing** before
  changing bytes. File identity, non-reparse paths and single hard-link count
  are checked. A directory handle prevents replacing the selected root.
- P2-C stopped when the file group was unavailable. Restart Manager is used for
  read-only holder discovery, including PID, creation time, executable path and
  user SID. Forced termination remains prohibited.
- Save and verify rollback bytes, then flush and verify the whole new group.
  Keep the transaction directory until NSIS completes. Failure restores the old
  group under the same locks; uninstall marks the whole group for deletion only
  after preflight/backup. Rollback preserves existing ACLs and file timestamps.
- Refuse rollback over a concurrent edit; retain backups and the launch barrier.
  Unknown/interrupted journals stop for inspection rather than blind replay.
- The three program entry points reject business startup while the transaction
  directory exists. Offline version/build-info queries remain compatible.
- Uninstall checks registration belongs to this installation, never removes
  user data, and leaves unknown installation-directory files alone.

R1 adds `InstallMetadata.cs` to the same finite helper and journal. Its scope is
the fixed In-Line ARP key, the vendor key's remembered installation directory,
and the current-user desktop/start-menu `In Line.lnk` paths. It is not a general
registry transaction framework. The current x64/currentUser/publisher scope is
explicitly gated; changing that packaging scope requires review.

- Acquire and identify owned shortcuts before changing bytes. A required path
  occupied by a foreign shortcut stops installation; optional/foreign uninstall
  paths are preserved. No prior best-effort shortcut write/delete is trusted.
- Keep original link bytes, ACL and timestamps in the recovery journal. Link
  writes use exclusive handles, flush and hash readback; deletion is checked
  again during finalize. New links retain the application's AppUserModelID.
- On a registry failure, restore links under retained handles along with the
  program group. Explicit later recovery verifies current bytes before writing;
  a concurrent replacement causes refusal and retains the journal/startup barrier.
- Snapshot and read back the product registration. Remember the chosen directory
  on successful installation; restore the previous value (or absence) on failure.
  Successful uninstall retains directory memory and never changes user data.
- Finish-page desktop creation is an optional action after installation. Its
  failure has a distinct warning and cannot claim the link was created.
- Do not perform irreversible jump-list/unpin cleanup before a transaction can
  fail. The required link lifecycle is guarded; shell pin/recent-item UI cleanup
  is outside the R1 acceptance claim.

R1 hosted native evidence and remaining gates are recorded separately in
`docs/MCP_PHASE2C_R1_ACCEPTANCE.md`. Power loss, device failure, enterprise policy,
second-user sessions and visual wizard/tray behavior retain their acceptance gates.
This protocol is verified recovery under stated conditions, not cross-resource
atomicity across Windows registry and files. R2 decision (2026-10-30) is option B: retain safe waiting and the recovery
barrier; defer product development. Long hangs remain unresolved, and the native
suite remains 12/13 with `ps-hang` unsatisfied.
Never clear a pending transaction directory blindly: inspect `journal.xml`,
verify the fixed-name backup hashes and current files, then use the guard's
explicit rollback operation only when ownership and expected bytes are confirmed.

`verify-installer-guard.ps1` uses only a newly created isolated directory,
synthetic data and console fixture processes that exit via private signal files.
It never invokes the native installer or touches an installed application.

## F5 interactive preparation

Installation and removal first acquire the existing installer lock. A real
sharing conflict can start a preparation attempt for an installation whose
launcher digest was recorded in its earlier verified file transaction. The
guard pins same-user, same-session targets by process handle, start time and
image identity. The installed launcher opens its bundled confirmation program.
The user confirms the operation in that program, then the targets drain admitted
work and exit cooperatively. Running CLI commands may finish normally. The guard
waits on the original process handles, then acquires all five exclusive file
handles before changing any file. A foreign or unverifiable holder stops the
operation. Silent and passive setup stop when interactive consent is required.

For an older installed version, exit through the tray and close its specific MCP
connections from their owning clients before retrying. Preserve the original
client configuration, authorization, data and paired migration backups. Use
normal client reconnect after maintenance. Cleanup of an abandoned preparation
never authorizes removing a pending recovery journal.

The interactive installer pauses for verified pre-write refusals. The wizard
reports a short reason and verified process names/PIDs where known. Use the tray
Exit command or disconnect the corresponding legacy MCP client, then choose
Retry in the same wizard. Each attempt starts a fresh guard after the previous
one exits and revalidates occupancy before entering the existing transaction.
Cancel ends the installation. Transaction errors, unconfirmed recovery and
helper errors keep their existing stop behavior. Silent setup cannot authorize
an interactive shutdown.
Structured failure details are stored in a current-user-only temporary log.

## Known compatibility limit: prolonged helper waits

The installer may continue waiting if its safety helper hangs. There is no fixed
cancellation or exit guarantee for every transaction. Do not forcibly terminate
PowerShell, NSIS or MCP processes or rerun installation/uninstallation while the
state is unconfirmed. Preserve the original journal, backups and existing logs;
never remove a transaction marker to bypass the launch barrier.

Active file handles and retained recovery files are different: after a process
exits it no longer holds its former handles, although another process may still
hold files. Retained recovery data alone is neither an active lock nor proof of
completion. This limitation has no automatic release waiver. See the concise
[Chinese user guidance and current gates](../../docs/MCP_PHASE2C_R2_B_CLOSEOUT.md).
F5's preparation wait applies before file replacement. It does not change the
historical transaction-helper hang behavior or reclassify that test.
