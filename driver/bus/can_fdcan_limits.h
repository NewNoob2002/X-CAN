#ifndef XCAN_CAN_FDCAN_LIMITS_H
#define XCAN_CAN_FDCAN_LIMITS_H

/* PLLQ，经 FDCAN_CKDIV /1。 */
#define CAN_FDCAN_CLOCK_HZ 48000000U

/*
 * 寄存器字段给出的范围（编程值 + 1）。RM0440 §44.4.7 FDCAN_NBTP：
 * NTSEG1[7:0]、NTSEG2[6:0]、NSJW[6:0]、NBRP[8:0]；§44.4.3 FDCAN_DBTP：
 * DTSEG1[4:0]、DTSEG2[3:0]、DSJW[3:0]、DBRP[4:0]。
 * 数据段 brp 收紧到 2：发送延迟补偿只允许 1 或 2（Bosch M_CAN Rev. 3.3.1 §2.3.4）。
 * 写进能力表，主机才会选出可用的时序，而不是在启动时才失败。
 */
#define CAN_FDCAN_NOMINAL_LIMITS                                                            \
    { .tseg1_min = 1U, .tseg1_max = 256U, .tseg2_min = 1U, .tseg2_max = 128U,              \
      .sjw_max = 128U, .brp_min = 1U, .brp_max = 512U, .brp_step = 1U }

#define CAN_FDCAN_DATA_LIMITS                                                               \
    { .tseg1_min = 1U, .tseg1_max = 32U, .tseg2_min = 1U, .tseg2_max = 16U,                \
      .sjw_max = 16U, .brp_min = 1U, .brp_max = 2U, .brp_step = 1U }

#endif
