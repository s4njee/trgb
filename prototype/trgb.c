// trgb: show CPU temperature on MSI Mystic Light (185-byte protocol) RGB headers.
//
// Reads Tctl from k10temp, maps it to a green -> red hue, and writes the colour
// straight to the board's HID controller. No OpenRGB server needed.
//
// Scale (defaults):  <= 70C green, hue ramps linearly, >= 88C red,
//                    >= 95C held for 10 s -> hardware flashing red until < 92C.

#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <getopt.h>
#include <limits.h>
#include <linux/hidraw.h>
#include <math.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <time.h>
#include <unistd.h>

#define MSI_VID      0x1462
#define MSI_PID      0x7D78
#define REPORT_ID    0x52
#define REPORT_LEN   185
#define SAVE_OFFSET  184  // must stay 0: never write the config to flash

// Zone offsets in the 185-byte feature report. Each zone starts with:
// effect, R, G, B, speed/brightness, R2, G2, B2, colour flags, ...
static const int zones[] = {
    1,   // JRGB1
    31,  // JRAINBOW1
    42,  // JRAINBOW2
    74, 84, 94, 104, 114, 124, 134, 144, 154, 164,  // on-board LEDs 0-9
    174, // JRGB2
};
#define NZONES (sizeof zones / sizeof zones[0])

enum { EFFECT_STATIC = 1, EFFECT_FLASHING = 3 };

static struct {
    double green, red, flash, flash_clear, flash_hold;
    double rise_tau, fall_tau;
    int interval_ms;
    int verbose, dry_run;
} cfg = {
    .green = 70, .red = 88, .flash = 95, .flash_clear = 92, .flash_hold = 10,
    .rise_tau = 0.25, .fall_tau = 1.0,
    .interval_ms = 100,
};

static volatile sig_atomic_t stop;
static void on_signal(int s) { (void)s; stop = 1; }

static double now_s(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

// ---- temperature -----------------------------------------------------------

static int open_tctl(void) {
    DIR *d = opendir("/sys/class/hwmon");
    if (!d) return -1;
    struct dirent *e;
    int fd = -1;
    while ((e = readdir(d)) && fd < 0) {
        if (e->d_name[0] == '.') continue;
        char path[512], name[64] = {0};
        snprintf(path, sizeof path, "/sys/class/hwmon/%s/name", e->d_name);
        FILE *f = fopen(path, "r");
        if (!f) continue;
        if (fgets(name, sizeof name, f) && strncmp(name, "k10temp", 7) == 0) {
            snprintf(path, sizeof path, "/sys/class/hwmon/%s/temp1_input", e->d_name);
            fd = open(path, O_RDONLY | O_CLOEXEC);
        }
        fclose(f);
    }
    closedir(d);
    return fd;
}

static int read_temp(int fd, double *out) {
    char buf[16];
    ssize_t n = pread(fd, buf, sizeof buf - 1, 0);
    if (n <= 0) return -1;
    buf[n] = 0;
    *out = strtol(buf, NULL, 10) / 1000.0;
    return 0;
}

// ---- HID -------------------------------------------------------------------

static int open_mystic(void) {
    DIR *d = opendir("/sys/class/hidraw");
    if (!d) return -1;
    struct dirent *e;
    int fd = -1;
    char want[64];
    snprintf(want, sizeof want, "HID_ID=0003:%08X:%08X", MSI_VID, MSI_PID);
    while ((e = readdir(d)) && fd < 0) {
        if (e->d_name[0] == '.') continue;
        char path[512], line[256];
        snprintf(path, sizeof path, "/sys/class/hidraw/%s/device/uevent", e->d_name);
        FILE *f = fopen(path, "r");
        if (!f) continue;
        int match = 0;
        while (fgets(line, sizeof line, f))
            if (strncasecmp(line, want, strlen(want)) == 0) match = 1;
        fclose(f);
        if (match) {
            snprintf(path, sizeof path, "/dev/%s", e->d_name);
            fd = open(path, O_RDWR | O_CLOEXEC);
            if (fd < 0) fprintf(stderr, "trgb: open %s: %s\n", path, strerror(errno));
        }
    }
    closedir(d);
    return fd;
}

static int get_report(int fd, uint8_t *r) {
    r[0] = REPORT_ID;
    int n = ioctl(fd, HIDIOCGFEATURE(REPORT_LEN), r);
    return n == REPORT_LEN ? 0 : -1;
}

static int set_report(int fd, uint8_t *r) {
    r[0] = REPORT_ID;
    r[SAVE_OFFSET] = 0;
    return ioctl(fd, HIDIOCSFEATURE(REPORT_LEN), r) == REPORT_LEN ? 0 : -1;
}

static void paint(uint8_t *r, int effect, uint8_t R, uint8_t G, uint8_t B) {
    for (size_t i = 0; i < NZONES; i++) {
        uint8_t *z = r + zones[i];
        z[0] = effect;
        z[1] = R; z[2] = G; z[3] = B;
        z[5] = R; z[6] = G; z[7] = B;
    }
}

// ---- colour ----------------------------------------------------------------

// Hue 120 (green) at cfg.green down to 0 (red) at cfg.red, full saturation.
static void temp_to_rgb(double t, uint8_t *R, uint8_t *G) {
    double hue = 120.0 * (cfg.red - t) / (cfg.red - cfg.green);
    if (hue < 0) hue = 0;
    if (hue > 120) hue = 120;
    if (hue <= 60) { *R = 255; *G = (uint8_t)lround(255 * hue / 60); }
    else           { *G = 255; *R = (uint8_t)lround(255 * (120 - hue) / 60); }
}

struct gauge_state { double smooth, hot_since; int flashing; };

static int gauge_step(struct gauge_state *state, double t, double now, double dt,
                      int has_sample, uint8_t *R, uint8_t *G) {
    if (has_sample) {
        double tau = t > state->smooth ? cfg.rise_tau : cfg.fall_tau;
        if (tau == 0) state->smooth = t;
        else state->smooth += (t - state->smooth) * (1 - exp(-dt / tau));
    }

    if (state->smooth >= cfg.flash) {
        if (state->hot_since < 0) state->hot_since = now;
        if (now - state->hot_since >= cfg.flash_hold) state->flashing = 1;
    } else {
        state->hot_since = -1;
        if (state->smooth < cfg.flash_clear) state->flashing = 0;
    }

    if (state->flashing) {
        *R = 255; *G = 0;
        return EFFECT_FLASHING;
    }
    temp_to_rgb(state->smooth, R, G);
    return EFFECT_STATIC;
}

// Used only by parity checking. Replay the same gauge_step as the live loop,
// with trace times instead of sleeps and no sysfs or controller access.
static int replay_trace(const char *path) {
    FILE *file = fopen(path, "r");
    if (!file) { perror(path); return 1; }
    char *line = NULL;
    size_t size = 0, line_no = 0;
    long long previous = -1;
    struct gauge_state state = { .hot_since = -1 };
    int result = 0;
    while (getline(&line, &size, file) >= 0) {
        line_no++;
        char *at = line + strspn(line, " \t\r\n");
        if (!*at || *at == '#') continue;
        char *end;
        errno = 0;
        long long first = strtoll(at, &end, 10);
        if (at == end || errno == ERANGE || (*end && *end != '#' && !strchr(" \t\r\n", *end))) goto invalid;
        at = end + strspn(end, " \t\r\n");
        long long ms, mc;
        if (!*at || *at == '#') {
            if (previous > LLONG_MAX - cfg.interval_ms) goto invalid;
            ms = previous < 0 ? 0 : previous + cfg.interval_ms;
            mc = first;
        } else {
            errno = 0;
            mc = strtoll(at, &end, 10);
            if (at == end || errno == ERANGE) goto invalid;
            end += strspn(end, " \t\r\n");
            if (*end && *end != '#') goto invalid;
            ms = first;
        }
        if (ms <= previous || mc < INT32_MIN || mc > INT32_MAX) goto invalid;

        double sample = mc / 1000.0;
        double dt = previous < 0 ? 0 : (ms - previous) / 1000.0;
        if (previous < 0) state.smooth = sample;
        uint8_t R, G;
        int effect = gauge_step(&state, sample, ms / 1000.0, dt, 1, &R, &G);
        printf("%lld %lld smooth %5.1f -> %s #%02X%02X00\n", ms, mc, state.smooth,
               effect == EFFECT_FLASHING ? "flashing" : "static", R, G);
        previous = ms;
        continue;

invalid:
        fprintf(stderr, "%s:%zu: invalid or nonmonotonic trace row\n", path, line_no);
        result = 1;
        break;
    }
    if (!result && (ferror(file) || previous < 0)) {
        fprintf(stderr, "%s: could not read a trace sample\n", path);
        result = 1;
    }
    free(line);
    fclose(file);
    return result;
}

// ---- main ------------------------------------------------------------------

static void usage(void) {
    fprintf(stderr,
        "usage: trgb [-g green] [-r red] [-f flash] [-c flash_clear] [-H hold_s]\n"
        "            [-i interval_ms] [-u rise_tau_s] [-d fall_tau_s] [-v] [-n] [--replay FILE]\n"
        "  -n  dry run: print colours, don't touch the controller\n"
        "  -v  verbose: print every colour change\n");
}

int main(int argc, char **argv) {
    const char *replay = NULL;
    static const struct option long_options[] = {
        {"replay", required_argument, NULL, 256}, {NULL, 0, NULL, 0},
    };
    int opt;
    while ((opt = getopt_long(argc, argv, "g:r:f:c:H:i:u:d:vnh", long_options, NULL)) != -1) {
        switch (opt) {
        case 'g': cfg.green = atof(optarg); break;
        case 'r': cfg.red = atof(optarg); break;
        case 'f': cfg.flash = atof(optarg); break;
        case 'c': cfg.flash_clear = atof(optarg); break;
        case 'H': cfg.flash_hold = atof(optarg); break;
        case 'i': cfg.interval_ms = atoi(optarg); break;
        case 'u': cfg.rise_tau = atof(optarg); break;
        case 'd': cfg.fall_tau = atof(optarg); break;
        case 'v': cfg.verbose = 1; break;
        case 'n': cfg.dry_run = 1; cfg.verbose = 1; break;
        case 256: replay = optarg; break;
        default: usage(); return opt == 'h' ? 0 : 2;
        }
    }
    if (cfg.red <= cfg.green || cfg.interval_ms < 10) { usage(); return 2; }
    if (replay) return replay_trace(replay);

    int tfd = open_tctl();
    if (tfd < 0) { fprintf(stderr, "trgb: k10temp sensor not found\n"); return 1; }

    uint8_t orig[REPORT_LEN], rep[REPORT_LEN];
    int hfd = -1;
    if (!cfg.dry_run) {
        hfd = open_mystic();
        if (hfd < 0) { fprintf(stderr, "trgb: MSI Mystic Light controller not found\n"); return 1; }
        if (get_report(hfd, orig) < 0) {
            fprintf(stderr, "trgb: controller did not return a %d-byte report\n", REPORT_LEN);
            return 1;
        }
        memcpy(rep, orig, sizeof rep);
    }

    struct sigaction sa = { .sa_handler = on_signal };
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);

    double t;
    if (read_temp(tfd, &t) < 0) { fprintf(stderr, "trgb: cannot read Tctl\n"); return 1; }
    struct gauge_state state = { .smooth = t, .hot_since = -1 };

    double last = now_s(), last_reopen = 0;
    int last_effect = -1;
    uint8_t lastR = 0, lastG = 0;
    struct timespec tick = { cfg.interval_ms / 1000, (cfg.interval_ms % 1000) * 1000000L };

    while (!stop) {
        double now = now_s(), dt = now - last;
        last = now;

        uint8_t R, G;
        int has_sample = read_temp(tfd, &t) == 0;
        int effect = gauge_step(&state, t, now, dt, has_sample, &R, &G);

        if (effect != last_effect || R != lastR || G != lastG) {
            if (cfg.verbose)
                printf("Tctl %5.1f  smooth %5.1f  -> %s #%02X%02X00\n",
                       t, state.smooth, state.flashing ? "FLASH" : "static", R, G);
            int ok = 1;
            if (!cfg.dry_run) {
                if (hfd < 0 && now - last_reopen > 2) {
                    last_reopen = now;
                    hfd = open_mystic();
                }
                paint(rep, effect, R, G, 0);
                if (hfd < 0 || set_report(hfd, rep) < 0) {
                    ok = 0;
                    if (hfd >= 0) { close(hfd); hfd = -1; }  // e.g. after suspend
                }
            }
            if (ok) { last_effect = effect; lastR = R; lastG = G; }
            fflush(stdout);
        }
        nanosleep(&tick, NULL);
    }

    if (!cfg.dry_run && hfd >= 0) {
        set_report(hfd, orig);  // hand the lights back as we found them
        close(hfd);
    }
    close(tfd);
    return 0;
}
