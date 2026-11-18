/*
 * RockWheel Installer: the oracle for the conversion's partition table.
 *
 *     ORACLE_SECTOR_SIZE=2048 convert <image file>
 *
 * Runs ipodpatcher's own write_dos_partition_table() on an image file, with
 * the calls main.c makes for `ipodpatcher <disk> --convert` before it: the
 * buffer, the partition table, the directory, the model, the macpod check,
 * the reopen for writing. main.c then formats a 512-byte iPod with its own
 * fat32format (format_partition, which ../ipodio-file.c leaves out): the
 * installer formats with newfs_msdos's result instead, as install.sh does
 * right after.
 *
 * Exit codes: 0 written; main.c's codes for its refusals; 20 and up for the
 * steps main.c reports without a code of its own (22: already a winpod,
 * "iPod is already FAT32, aborting").
 *
 * GPL-2.0-or-later.
 */

#include <stdio.h>
#include <string.h>

#include "ipodio.h"
#include "ipodpatcher.h"

int main(int argc, char** argv)
{
    struct ipod_t ipod;

    if (argc != 2) {
        fprintf(stderr, "usage: convert <image>\n");
        return IPOD_WRONG_ARGUMENTS;
    }
    memset(&ipod, 0, sizeof(ipod));
    if (ipod_alloc_buffer(&ipod, BUFFER_SIZE) < 0) {
        return 20;
    }
    strncpy(ipod.diskname, argv[1], sizeof(ipod.diskname) - 1);
    if (ipod_open(&ipod, 0) < 0) {
        return IPOD_ACCESS_DENIED;
    }
    if (read_partinfo(&ipod, 0) < 0) {
        return IPOD_PARTITION_ERROR;
    }
    if (ipod.pinfo[0].start == 0) {
        return IPOD_PARTITION_ERROR;
    }
    read_directory(&ipod);
    if (ipod.nimages <= 0) {
        return IPOD_IMAGE_ERROR;
    }
    if (getmodel(&ipod, (ipod.ipod_directory[ipod.ososimage].vers >> 8)) < 0) {
        return IPOD_UNKNOWN_FW_VERSION;
    }
    if (!ipod.macpod) {
        return 22;
    }
    if (ipod_reopen_rw(&ipod) < 0) {
        return IPOD_CANNOT_REOPEN;
    }
    if (write_dos_partition_table(&ipod) < 0) {
        return 23;
    }
    ipod_close(&ipod);
    return 0;
}
