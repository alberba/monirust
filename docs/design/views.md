# Views, columns and number formats

Six views of the same processes, chosen from the toolbar's segmented control, View › All / CPU / Memory / Disk / Network / Energy, or ⌘1 to ⌘6. The chosen view is remembered between launches, and each view remembers its own sort, column widths and order in the user defaults.

| View | Columns | Bottom panel |
| --- | --- | --- |
| All | Name, % CPU, Memory, Processes, PID | CPU split; memory; processes and apps; CPU and memory history graphs (both smaller, or the CPU graph alone if both do not fit) |
| CPU | Name, % CPU, CPU Time, Threads, Processes, PID | CPU split; threads; processes; CPU history graph |
| Memory | Name, Memory, Compressed Memory, Processes, PID | physical memory, memory used, cached files, swap used; memory pressure history graph |
| Disk | Name, Bytes Written, Bytes Read, Write/s, Read/s, Processes, PID | data read/s, data written/s, data read, data written; disk throughput history graph |
| Network | Name, Sent Bytes, Received Bytes, Sent/s, Received/s, Processes, PID | whole-machine data sent and received per second and in total; network rate history graph |
| Energy | Name, Power, Preventing Sleep, Processes, PID | readable processes and their summed power; on a Mac with a battery, its charge and remaining time; power history graph |

- Adding a view is adding its columns, any panels and history graphs it needs and one entry in `VIEWS`; the existing views do not change.
- Switching views keeps the selection, expanded groups, scroll position and search. The outline's columns and sort descriptor are replaced in place, never reloaded. Switching views starts the view's graphs empty.
- Each view reads only the figures it shows: All reads per-process and machine CPU and memory figures (plus the memory pressure level sampled with the memory figures); CPU adds CPU Time, Threads and the machine thread count; Memory adds Compressed Memory and the machine memory figures, with memory pressure only while shown; Disk adds per-process disk bytes and rates and the machine block-storage figures, with the disk counters read only while shown; Network reads per-process network counters and whole-machine interface counters, and no other view reads network counters; Energy reads the per-process energy counter, the list of power assertions and the battery, and no other view asks for any of them.
- Group rows sum the readable members for every figure shown, as before; the sorting and displayed totals count only the members the visibility options leave in and ignore the search text.
- Swap is a whole-machine figure in the Memory panel; macOS does not publish it per process.

## Columns

| Column | Used by | Width | Alignment | First click sorts |
| --- | --- | --- | --- | --- |
| Name | All, CPU, Memory, Disk, Network, Energy | 280, min 120, absorbs window resizing | Left | A to Z |
| % CPU | All, CPU | 64 | Right | Highest first |
| CPU Time | CPU | 88 | Right | Highest first |
| Threads | CPU | 64 | Right | Highest first |
| Memory | All, Memory | 84 | Right | Highest first |
| Compressed Memory | Memory | 132 | Right | Highest first |
| Bytes Written | Disk | 100 | Right | Highest first |
| Bytes Read | Disk | 100 | Right | Highest first |
| Write/s | Disk | 84 | Right | Highest first |
| Read/s | Disk | 84 | Right | Highest first |
| Sent Bytes | Network | 88 | Right | Highest first |
| Received Bytes | Network | 110 | Right | Highest first |
| Sent/s | Network | 72 | Right | Highest first |
| Received/s | Network | 80 | Right | Highest first |
| Power | Energy | 80 | Right | Highest first |
| Preventing Sleep | Energy | 120 | Right | Yes first |
| Processes | All, CPU, Memory, Disk, Network, Energy | 72 | Right | Highest first |
| PID | All, CPU, Memory, Disk, Network, Energy | 64 | Right | Highest first |

In Spanish these columns are wider, because their titles are: CPU Time 104, Threads 92, Sent Bytes 98, Received/s 84, Preventing Sleep 160. A width the user has not changed follows the language; a changed one stays, even at the default of the other language (it is then saved half a point wider, to tell them apart). Tests in `src/app/cells.rs` and `src/app/window.rs` check that every title fits its column, that every Spanish table fits the default window, and that the bottom panels do not overlap at the minimum width, in both languages. The CPU view keeps its graph at the minimum width in both.

## Numbers

| Value | Format | Example |
| --- | --- | --- |
| % CPU | One decimal; 100 is one full core, so busy apps exceed 100 | `12.3`, `245.0` |
| CPU Time | `M:SS.ss` under an hour, `H:MM:SS.ss` from an hour; one hundredth of a second | `1:07.75`, `1:02:03.45` |
| Memory below 1 MB | Whole KB | `976 KB` |
| Memory below 1 GB | One decimal, MB | `412.5 MB` |
| Memory from 1 GB | Two decimals, GB | `3.62 GB` |
| Bytes Written / Bytes Read / Sent Bytes / Received Bytes | Same units as Memory | `412.5 MB`, `3.62 GB` |
| Byte rates (Write/s, Read/s, Sent/s, Received/s) | Whole B/s below 1 KB/s, one decimal in KB/s and MB/s below 1 GB/s, two decimals in GB/s; unit chosen after rounding | `512 B/s`, `1.2 MB/s`, `1.50 GB/s` |
| Power | Two decimals and ` W`; below 0.005 W it reads `0.00 W` | `0.65 W`, `12.35 W` |
| Battery charge | Whole percent | `80 %` |
| Battery time | `H:MM` | `3:12` |
| Summary percentages | Two decimals and ` %` | `16.84 %` |
| Counts and PIDs | Integer, no grouping | `619`, `10392` |
| Undisclosed | Em dash | `—` |

Units are binary (1 GB = 1024 MB), as in Activity Monitor's memory columns. Activity Monitor's Disk tab shows the same block-storage totals in decimal units (1 TB = 1000 GB). The decimal separator follows the user's region, not the language of the window (`12,3` in Spain). All numeric columns are right-aligned.
