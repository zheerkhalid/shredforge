# Security

ShredForge overwrites and deletes data. A safety bug can destroy files. Please do not open a public issue for a vulnerability.

## Report a vulnerability

Use GitHub private vulnerability reporting on this repository:

https://github.com/zheerkhalid/shredforge/security/advisories/new

If that page is not available, contact the repository owner privately. Do not publish the details until a fix is released.

## Supported versions

Only the latest release is supported.

## What to include

- The version, from `ShredForge.exe --version`
- What you did
- What happened
- Whether the job was started from the window, the command line, the Explorer menu, or a schedule

## Out of scope

These are known limits of overwriting, not bugs by themselves:

- Copies in backups, cloud sync, or shadow copies
- Data an SSD or USB stick has already moved internally
- A file that another program still has open
