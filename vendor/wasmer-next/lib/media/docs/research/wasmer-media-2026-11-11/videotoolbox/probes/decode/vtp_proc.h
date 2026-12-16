// vtp_proc.h - find VideoToolbox helper processes and read their CPU time (libproc, no privileges).
#import <libproc.h>
#import <mach/mach_time.h>

typedef struct { pid_t pid, ppid; uid_t uid; char name[64]; double cpu; int ok; } Helper;

static inline double pid_cpu(pid_t pid, int *ok) {
    struct rusage_info_v4 ri;
    if (proc_pid_rusage(pid, RUSAGE_INFO_V4, (rusage_info_t *)&ri) != 0) { *ok = 0; return 0; }
    static mach_timebase_info_data_t tb;
    if (!tb.denom) mach_timebase_info(&tb);
    *ok = 1;
    return (double)(ri.ri_user_time + ri.ri_system_time) * tb.numer / tb.denom / 1e9;
}

static inline int helpers(Helper *out, int max) {
    static pid_t pids[8192];
    int n = proc_listallpids(pids, sizeof pids), k = 0;
    for (int i = 0; i < n && k < max; i++) {
        char name[128] = "";
        proc_name(pids[i], name, sizeof name);
        if (!strstr(name, "VTDecoder") && !strstr(name, "VTEncoder") && !strstr(name, "videocodecd") && !strstr(name, "mediaplaybackd")) continue;
        struct proc_bsdinfo bi;
        memset(&bi, 0, sizeof bi);
        proc_pidinfo(pids[i], PROC_PIDTBSDINFO, 0, &bi, sizeof bi);
        Helper h = {pids[i], (pid_t)bi.pbi_ppid, bi.pbi_uid, "", 0, 0};
        snprintf(h.name, sizeof h.name, "%s", name);
        h.cpu = pid_cpu(pids[i], &h.ok);
        out[k++] = h;
    }
    return k;
}

// libSystem export (not in a public header): the pid the system holds responsible for another pid.
extern pid_t responsibility_get_pid_responsible_for_pid(pid_t) __attribute__((weak_import));

// The VTDecoderXPCService that exists now but is not in `before`. Call it ONCE, immediately after the first
// VTDecompressionSessionCreate of the process: launchd starts the helper inside that call, so the window in which
// another program's helper could be mistaken for ours is the ~70 ms of that call.
static inline pid_t new_decoder_helper(Helper *before, int nb) {
    Helper now[64];
    int n = helpers(now, 64);
    for (int i = 0; i < n; i++) {
        int seen = 0;
        for (int j = 0; j < nb; j++) if (before[j].pid == now[i].pid) seen = 1;
        if (!seen && strstr(now[i].name, "VTDecoder")) return now[i].pid;
    }
    return -1;
}
