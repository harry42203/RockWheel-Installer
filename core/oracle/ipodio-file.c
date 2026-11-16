/*
 * RockWheel Installer: the oracle test's stand-in for ipodpatcher's
 * ipodio-posix.c. The same calls, on a disk image file: no ioctl(), no
 * diskutil, nothing that could reach a device. The sector size comes from
 * ORACLE_SECTOR_SIZE (ipodio-posix.c asks the device).
 *
 * ipod_alloc_buffer, ipod_read and ipod_write are ipodio-posix.c's, so the
 * buffer starts as ipodpatcher's does: a fresh malloc. ORACLE_POISON=1 fills
 * it with 0xa5 first, to show which bytes of the result come from it.
 *
 * GPL-2.0-or-later.
 */

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>

#include "ipodio.h"

void ipod_print_error(char* msg)
{
    perror(msg);
}

int ipod_open(struct ipod_t* ipod, int silent)
{
    const char* ss = getenv("ORACLE_SECTOR_SIZE");

    ipod->dh = open(ipod->diskname, O_RDONLY);
    if (ipod->dh < 0) {
        if (!silent) perror(ipod->diskname);
        if (errno == EACCES) return -2;
        else return -1;
    }
    ipod->sector_size = ss ? atoi(ss) : 512;
    ipod->sectors_per_track = 63;
    ipod->num_heads = 255;
    return 0;
}

int ipod_reopen_rw(struct ipod_t* ipod)
{
    close(ipod->dh);
    ipod->dh = open(ipod->diskname, O_RDWR);
    if (ipod->dh < 0) {
        perror(ipod->diskname);
        return -1;
    }
    return 0;
}

int ipod_close(struct ipod_t* ipod)
{
    close(ipod->dh);
    return 0;
}

int ipod_scsi_inquiry(struct ipod_t* ipod, int page_code,
                      unsigned char* buf, int bufsize)
{
    (void)ipod; (void)page_code; (void)buf; (void)bufsize;
    return -1;
}

int ipod_alloc_buffer(struct ipod_t* ipod, int bufsize)
{
    ipod->sectorbuf = malloc(bufsize);
    if (ipod->sectorbuf == NULL) {
        return -1;
    }
    if (getenv("ORACLE_POISON")) {
        memset(ipod->sectorbuf, 0xa5, bufsize);
    }
    return 0;
}

int ipod_dealloc_buffer(struct ipod_t* ipod)
{
    if (ipod->sectorbuf == NULL) {
        return -1;
    }
    free(ipod->sectorbuf);
    ipod->sectorbuf = NULL;
    return 0;
}

int ipod_seek(struct ipod_t* ipod, unsigned long pos)
{
    off_t res = lseek(ipod->dh, pos, SEEK_SET);
    if (res == -1) {
        return -1;
    }
    return 0;
}

ssize_t ipod_read(struct ipod_t* ipod, int nbytes)
{
    if (ipod->sectorbuf == NULL) {
        return -1;
    }
    return read(ipod->dh, ipod->sectorbuf, nbytes);
}

ssize_t ipod_write(struct ipod_t* ipod, int nbytes)
{
    if (ipod->sectorbuf == NULL) {
        return -1;
    }
    return write(ipod->dh, ipod->sectorbuf, nbytes);
}

int format_partition(struct ipod_t* ipod, int partition)
{
    (void)ipod; (void)partition;
    return -1;
}
