#ifndef FORGE_IO_H
#define FORGE_IO_H

#include <stdint.h>

#define FORGE_IO_OFFSET      8192u
#define FORGE_SENTINEL_OFF   16380u
#define FORGE_TRACE_OFFSET   16384u
#define FORGE_SENTINEL_MAGIC 0x5A170000u

#define N_IN   14
#define N_HID  8
#define N_OUT  6
/* 14*8 + 8 + 8*6 + 6 = 174 weights, padded to 176 for 16-byte SIMD alignment */
#define N_WEIGHTS 174
#define N_WEIGHTS_PAD 176

#define MODE_EVAL_ONLY       0u
#define MODE_EVAL_BRANCHED   1u
#define MODE_TRACE_EVAL      2u

#define FAULT_NONE           0u
#define FAULT_DROP           1u
#define FAULT_WALL           2u
#define FAULT_CRUSH          3u
#define FAULT_TORQUE         4u
#define FAULT_TIMEOUT        5u

typedef struct {
    /* 0..56: Identity, control mode, episode telemetry */
    uint32_t id;
    uint32_t mode;
    uint32_t rng;
    uint32_t regime;          /* 0..99 (10 mass tiers x 10 friction/slap tiers) */
    uint32_t steps;           /* control steps taken (max 160 @ 50Hz = 3.2s) */
    uint32_t substeps;        /* 3D physics contact substeps executed (200Hz) */
    uint32_t solved;          /* 1 = seated >=28mm in 2.5mm hole & held steady */
    uint32_t fault;           /* FAULT_* code */
    uint32_t stage;           /* highest stage reached: 0=reach,1=grasp,2=clear,3=chamfer,4=seated */
    uint32_t branches_used;   /* number of in-memory contact branches forked */
    float    peak_force_n;    /* peak 3D wrist contact force (crush limit = 25.0 N) */
    float    final_depth_mm;  /* peg insertion depth in mm (target = 28..30 mm) */
    float    reward;          /* staged shaped fitness for ES/GRPO ranking */
    float    min_tip_err_mm;  /* closest horizontal alignment to socket bore (mm) */

    /* 56..96: Per-sandbox Sim-to-Real domain randomization parameters */
    float    mass_kg;         /* 0.15 .. 1.50 kg */
    float    friction_mu;     /* 0.22 .. 0.92 */
    float    slap_fx_n;       /* lateral mid-air disturbance X (-8.5 .. +8.5 N) */
    float    slap_fy_n;       /* lateral mid-air disturbance Y (-4.0 .. +4.0 N) */
    float    vis_err_x_m;     /* camera calibration bias X (-0.0045 .. +0.0045 m) */
    float    vis_err_y_m;     /* camera calibration bias Y (-0.0045 .. +0.0045 m) */
    float    pick_x_m;        /* table pick pose X */
    float    pick_y_m;        /* table pick pose Y */
    float    sock_x_m;        /* precision socket X */
    float    sock_y_m;        /* precision socket Y */

    /* 96..1728: Neural Residual Force-Impedance Policy (18 -> 16 -> 6, 406 floats) */
    float    weights[N_WEIGHTS_PAD];
} ForgeIO;

/* Optional 3D replay frame written to FORGE_TRACE_OFFSET only in MODE_TRACE_EVAL */
typedef struct {
    float joint_q[7];
    float ee_pos[3];
    float peg_pos[3];
    float wrist_force[3];
    float grip_gap;
    uint32_t stage;
} ForgeTraceFrame;

_Static_assert(sizeof(ForgeIO) == 800, "ForgeIO exact 800-byte binary layout");
_Static_assert(FORGE_IO_OFFSET + sizeof(ForgeIO) < 16000, "Fits inside first 16 KiB OS page");

#endif
