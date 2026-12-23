# How ShredForge works

Plain answers to three questions: what does ShredForge do to your data, what
does each algorithm write, and what can no shredder promise.

## Deleting is not erasing

When you delete a file, Windows only removes its entry from the folder and
marks the space as free. The bytes stay on the drive until something else
happens to be written over them, which is why recovery programs work.
Shredding writes over those bytes first and removes the entry afterwards.

**Shredding cannot be undone.** There is no Recycle Bin and no undo. That is
the point of the program, and the reason every job shows what will be
destroyed and waits for you.

## What happens to a file

For every file, in this order:

1. Read-only, hidden and system attributes are cleared.
2. Alternate data streams (extra hidden content attached to a file, such as
   the "downloaded from the internet" mark) are overwritten and removed.
3. The data is overwritten in place, once per pass of the chosen algorithm.
   After every pass Windows is told to flush the data to the drive.
4. The unused tail of the file's last cluster (the "cluster tip") is
   overwritten too. It can hold bytes of an older, longer version of the file.
5. If verification is on, the last pass is read back from the drive (not from
   Windows' file cache) and compared.
6. The file is cut to zero length and its dates are set to 1 January 1980.
7. The name is replaced several times by random names of the same length, so
   the old name is overwritten in the folder's records.
8. The file is deleted.

Folders are emptied first; then their dates are reset, and they are renamed
and removed the same way.

**Links are never followed.** If a folder contains a junction or a symbolic
link, the link is removed and whatever it points to is left alone. Files and
folders in OneDrive are not links, although Windows marks them in a similar
way: they are overwritten like any other. A file that is only online is
downloaded by Windows when it is opened.

**The Recycle Bin** keeps two files for every deleted item: the data and a
small record. The data is shredded first, and the record only when the data is
gone, so an item that was in use stays visible in the bin.

**Files in use** cannot be overwritten. They are reported and left untouched.
You can ask ShredForge to offer them again after your next sign-in; it then
opens with those files in the list and asks as usual.

## The algorithms

One pass of random data is enough on any drive made this century. More passes
do not make data "more gone"; they cost time and wear. The longer algorithms
are there because some policies and contracts still name them.

| Algorithm | Passes | What is written |
|---|---|---|
| Random (default) | 1 | random data |
| Zero fill | 1 | zeros |
| One fill | 1 | ones (0xFF) |
| NIST SP 800-88 Clear | 1 + verify | zeros, then read back |
| British HMG IS5 Baseline | 1 + verify | zeros, then read back |
| Russian GOST R 50739-95 | 2 | zeros, random |
| British HMG IS5 Enhanced | 3 + verify | zeros, ones, random |
| US DoD 5220.22-M | 3 + verify | zeros, ones, random |
| US Army AR 380-19 | 3 + verify | random, zeros, ones |
| US Air Force AFSSI-5020 | 3 + verify | zeros, ones, random |
| US DoD 5220.22-M ECE | 7 | zeros, ones, random, random, zeros, ones, random |
| Canadian RCMP TSSIT OPS-II | 7 + verify | zeros and ones alternating six times, then random |
| German VSITR | 7 | zeros and ones alternating six times, then 0xAA |
| Bruce Schneier's method | 7 | ones, zeros, then five random passes |
| Pfitzner's method | 33 | 33 random passes |
| Peter Gutmann's method | 35 | 4 random, 27 fixed patterns, 4 random |
| Custom | 1 to 99 | your own list, from the Algorithms page |

"+ verify" means the algorithm itself asks for the result to be read back, so
ShredForge always verifies with it. Random data comes from a ChaCha stream
keyed by the Windows cryptographic generator; because the stream can be
replayed, a random pass can be verified byte for byte.

### Where sources disagree

These standards were written for other purposes and are described differently
in different places. ShredForge implements the commonly cited sequence and
names it honestly:

- **NIST SP 800-88** does not prescribe a pattern for "Clear"; it asks for at
  least one overwrite pass and verification. ShredForge uses zeros. NIST's
  stronger "Purge" level needs drive firmware commands and is not something
  file-level software can provide.
- **DoD 5220.22-M**: the manual named "a character, its complement, then a
  random character, and verify" and never fixed the character. Zeros and ones
  are the usual choice. The 7-pass "ECE" variant is commonly given as the
  3-pass sequence, a random pass, and the 3-pass sequence again. Current US
  guidance refers to NIST SP 800-88 instead of this manual.
- **GOST R 50739-95** is cited both as "zeros, then random" (used here) and as
  a single random pass.
- **HMG IS5 Enhanced**, **AFSSI-5020** and **DoD 5220.22-M** come out as the
  same three passes; **AR 380-19** uses them in a different order.
- **AR 380-19, AFSSI-5020, RCMP TSSIT OPS-II**: the "character" passes are
  implemented as zeros and ones.
- **Schneier**: ones, zeros, then five random passes, as in *Applied
  Cryptography*.
- **Gutmann**: the 27 fixed passes are written in the order of the paper's
  table (the paper suggests shuffling them; the order has no effect on a
  modern drive). The method targeted drive encodings of the early 1990s, and
  its author has said that on modern drives a few random passes are all that
  makes sense.

## Free space, volumes and disks

**Free space wipe** fills the free space of a volume with temporary files
(inside a `ShredForge-wipe-…` folder), rewrites them once per further pass,
and deletes them. The folder is kept uncompressed even on a compressed drive,
so that a pass of zeros really takes up the space. Files you deleted earlier the ordinary way are then gone.
Optionally thousands of tiny files are created as well: the contents of very
small files live inside the NTFS file table, and this reuses those records.
The temporary folder is removed whether the job finishes, fails or is
cancelled. If the PC loses power in the middle, the Free space page offers to
remove the leftovers.

**Volume wipe** locks and dismounts one drive letter and overwrites it from
the first sector to the last: files, free space and the file system itself.
Afterwards Windows will ask to format it.

**Disk wipe** does the same to a whole physical disk, including every
partition and the partition table. Afterwards the disk is uninitialised.

Both need administrator rights; ShredForge asks for them only when you start
such a job. A drive letter or disk number can belong to another drive a
moment later, so ShredForge remembers which drive you confirmed (model, serial
number, size, partition table and volume) and compares all of it with the
opened drive before the first write. If anything differs, nothing is written.
Verification reads back either a few hundred samples spread over
the device or everything, as you choose.

## What ShredForge refuses, always

These rules are in the engine, not only in the window, and cannot be switched
off:

- the volume Windows is installed on, and the physical disk it is on;
- the drive ShredForge itself runs from, and volumes holding a paging file;
- the Windows folder and the Program Files folders, with everything inside;
- your profile folder as a whole, the folder holding all profiles, and
  anything inside another user's profile;
- the partition this PC starts from, and the disk it is on;
- drive roots as "folders" (wipe the volume instead);
- any path that turns out to be inside one of these after following links.

If ShredForge cannot work out which disk holds Windows, it refuses every disk
wipe.

## What no shredder can promise

### SSDs, USB sticks and memory cards

Flash storage does not overwrite in place. When you write to "the same"
location, the drive writes to fresh cells and retires the old ones later
(wear levelling), and it keeps spare cells no program can address. So:

- **Shredding single files on flash is a best effort.** The file is
  unreadable through Windows afterwards, but stale copies of some blocks can
  remain inside the drive until it recycles them. ShredForge says so whenever
  an item is on flash.
- **TRIM helps.** On an SSD with TRIM, Windows tells the drive which blocks
  are free, and most drives then return nothing for them. "Optimise drives"
  in Windows sends TRIM for all free space again; ShredForge links to it.
  The confirmation says whether the drive supports TRIM and whether Windows
  has it switched on. If it is off, an administrator can switch it on with
  `fsutil behavior set DisableDeleteNotify 0`.
- **More passes do not help on flash.** They only wear the drive. ShredForge
  says so when you pick a multi-pass algorithm for an SSD or USB stick.
- **To retire a whole SSD**, use the manufacturer's secure erase tool (or the
  firmware's sanitize command), or keep the drive encrypted from day one
  (BitLocker) so that wiping it only has to destroy the key. A full overwrite
  with ShredForge covers every address Windows can see, not the spare area.

### Hard disks

Overwriting works on a hard disk. The exceptions are sectors the drive has
retired as bad (they are no longer reachable) and sectors that fail during
the wipe; ShredForge counts and reports the latter. A failing drive that
held secrets should be destroyed physically.

### Copies that are somewhere else

ShredForge destroys what you point it at. It does not know about:

- **Backups**, File History, and system images.
- **Cloud-synced folders** (OneDrive, Dropbox and the like): the service
  keeps its copy, often with a version history and its own recycle bin.
- **Shadow copies / restore points**: Windows may hold older versions of a
  file in "Previous Versions".
- **Other places the content went**: temporary files of the program that
  edited it, thumbnails, the search index, e-mail attachments, the paging and
  hibernation files, a copy on a USB stick.
- **The file system journal** (NTFS `$LogFile`, the change journal): these
  can keep file names and small fragments for a while. Scrubbing the name
  reduces this; only a volume wipe removes it entirely.
- **Compressed, sparse or encrypted (EFS) files**: NTFS may store new data
  for such files in different clusters, leaving the old ones in free space.
  ShredForge notes this in the report; a free space wipe afterwards deals
  with it.
- **Hard links**: if a file has a second name elsewhere, both names share
  the same data, and that data is overwritten. The other name stays behind as
  an empty file; the report tells you when this happened.

If all of that matters for what you are protecting, the reliable order is:
encrypt the drive, shred what you no longer need, wipe free space now and
then, and wipe (or securely erase) the whole drive before it leaves your
hands.

## Schedules

The Schedule page creates jobs that Windows starts by itself: every day,
every week or every month, at a time you choose, whether ShredForge is open
or not. Three kinds of job can be scheduled: shredding the Recycle Bin,
wiping the free space of a volume, and shredding everything inside one
folder (the folder itself stays). Whole volumes and disks cannot.

A scheduled job does not ask each time, which is the point of it. You
confirm once, when you create the schedule (for a folder, by typing SHRED).
What it means in practice:

- A schedule for a folder remembers the volume the folder is on. If another
  drive has that letter when the job starts, the job is refused.
- Each schedule is one task in Windows Task Scheduler, for your account
  only and with ordinary rights. The task only names the schedule; what the
  job does is read from ShredForge's own list when it runs. Remove or switch
  off the schedule in ShredForge and the task can no longer do anything.
- Every safety rule above applies to every run.
- Every run leaves a report on the Reports page, marked with its schedule.
- The PC must be on and you must be signed in. A run that was missed starts
  as soon as possible afterwards.
- Uninstalling ShredForge removes its tasks. If you use the portable copy
  and delete it, remove your schedules first (or run
  `ShredForge.exe --remove-schedules`).

## Reports

Every job leaves an erasure report: what was targeted, the algorithm and its
passes, the verification result, start and end time, the amount written,
every problem, and for volumes and disks the model, serial number and size.
Reports are kept in `%LOCALAPPDATA%\ShredForge\reports` as text and JSON
(and HTML if enabled). A report states what the program did. It is not a
certificate that data is unrecoverable by any means; the sections above say
where the limits are.

## Command line

```
ShredForge.exe --shred <paths...> [--method <name>] [--verify] [--yes]
ShredForge.exe --shred-contents <folder> --yes
ShredForge.exe --recycle-bin --yes
ShredForge.exe --free-space E: --yes
ShredForge.exe --wipe-volume E: --confirm E:
ShredForge.exe --wipe-disk 2 --confirm DISK2
ShredForge.exe --dry-run --shred <paths...>
ShredForge.exe --list-methods | --list-drives
```

Without `--yes`, `--shred` opens the window with the items listed and asks.
`--dry-run` reports what would happen and touches nothing. Exit codes: 0
done, 1 done with problems, 2 bad command line, 3 refused by a safety rule,
4 cancelled, 5 administrator rights needed, 6 failed. Put paths that contain
spaces in quotes. Jobs on the command line cannot be combined with `--demo`.

## The Explorer menu

"Shred with ShredForge" is registered for your account only
(`HKCU\Software\Classes`). On Windows 11 it is under "Show more options".
Selecting many items opens one window with all of them. The menu never
shreds by itself: it opens the confirmation.
