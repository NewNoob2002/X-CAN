#ifndef XCAN_CAN_FDCAN_LIMITS_H
#define XCAN_CAN_FDCAN_LIMITS_H

/* 位时序基准时钟暂定 48 MHz（PLLQ），M3 选定 FDCAN 内核时钟后最终确定。 */
#define CAN_FDCAN_CLOCK_HZ 48000000U

/*
 * 寄存器字段给出的范围（编程值 + 1）。RM0440 §44.4.7 FDCAN_NBTP：
 * NTSEG1[7:0]、NTSEG2[6:0]、NSJW[6:0]、NBRP[8:0]；§44.4.3 FDCAN_DBTP：
 * DTSEG1[4:0]、DTSEG2[3:0]、DSJW[3:0]、DBRP[4:0]。
 */
#define CAN_FDCAN_NOMINAL_LIMITS                                                            \
    { .tseg1_min = 1U, .tseg1_max = 256U, .tseg2_min = 1U, .tseg2_max = 128U,              \
      .sjw_max = 128U, .brp_min = 1U, .brp_max = 512U, .brp_step = 1U }

#define CAN_FDCAN_DATA_LIMITS                                                               \
    { .tseg1_min = 1U, .tseg1_max = 32U, .tseg2_min = 1U, .tseg2_max = 16U,                \
      .sjw_max = 16U, .brp_min = 1U, .brp_max = 32U, .brp_step = 1U }

#endif
