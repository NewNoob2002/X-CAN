#include "fdcan.h"

#include <stddef.h>

#include "can_fdcan_limits.h"
#include "can_port_if.h"
#include "fdcan_logic.h"
#include "stm32g431xx.h"

#define IRQ_PRIORITY 5U
#define INIT_POLLS 1024U
/* RM0440 §44.3.6 图 670：G431 的各区大小与地址固定。 */
#define RX_FIFO0_OFFSET 0x0B0U
#define RX_FIFO1_OFFSET 0x188U
#define TX_EVENTS_OFFSET 0x260U
#define TX_BUFFERS_OFFSET 0x278U
#define TX_EVENT_WORDS 2U
/* 错误标志至多 12 位、界定符 8 位、帧间隔 3 位、被动错误的挂起 8 位，共 31 位。 */
#define ERROR_RECOVERY_BITS 32U

#define RX_INTERRUPTS (FDCAN_IR_RF0N | FDCAN_IR_RF0L | FDCAN_IR_RF1N | FDCAN_IR_RF1L)
#define PROTOCOL_INTERRUPTS (FDCAN_IR_PEA | FDCAN_IR_PED)
#define STATUS_INTERRUPTS (FDCAN_IR_EW | FDCAN_IR_EP | FDCAN_IR_BO)
#define ALL_INTERRUPT_FLAGS ((FDCAN_IR_ARA << 1U) - 1U)

typedef struct
{
    can_frame_t frame;
    uint32_t tag;
    uint32_t timestamp_us;
    bool sent;
} tx_slot_t;

typedef struct
{
    uint32_t index;
    uint32_t count;
} fifo_cursor_t;

_Static_assert((FDCAN_RXF0S_F0FL == FDCAN_RXF1S_F1FL) && (FDCAN_RXF0S_F0GI == FDCAN_RXF1S_F1GI),
               "RX FIFO status layouts differ");

static can_capabilities_t const s_capabilities = {
    .available = true,
    .modes = FDCAN_MODE_MASK,
    .clock_hz = CAN_FDCAN_CLOCK_HZ,
    .nominal = CAN_FDCAN_NOMINAL_LIMITS,
    .data = CAN_FDCAN_DATA_LIMITS,
};

static fdcan_ring_t s_ring;
static tx_slot_t s_tx[FDCAN_TX_SLOTS];
static uint8_t s_tx_order[FDCAN_TX_SLOTS];
static uint32_t s_tx_read;
static uint32_t s_tx_count;
static uint32_t s_tx_busy;
static uint32_t s_modes;
static uint32_t s_tx_hold_us; /* 单次发送失败后的禁发时长 */
static uint32_t s_tx_failed_us;
static bool s_tx_hold;
static uint32_t s_interrupts;
static can_notify_fn_t s_notify;
static bool s_initialized;
static bool s_running;
static bool s_needs_recovery;
static bool s_recovering;
static volatile bool s_detach_pending;

static can_status_t s_status[2] = { { .state = CAN_STATE_STOPPED }, { .state = CAN_STATE_STOPPED } };
static atomic_uint s_status_index;
static atomic_uint s_irq_max_cycles;
static atomic_uint s_error_events_lost;

/** @brief 处理 FDCAN 的唯一中断线。 */
void FDCAN1_IT0_IRQHandler(void);

/** @brief 有界等待 INIT/CCE 跨时钟域生效。 @param mask 关注位。 @param expected 期望值。
 *  @return 控制器是否确认。 */
static bool wait_cccr(uint32_t mask, uint32_t expected)
{
    for (uint32_t poll = 0U; poll < INIT_POLLS; ++poll)
    {
        if ((FDCAN1->CCCR & mask) == expected)
        {
            return true;
        }
    }
    return false;
}

/** @brief 复位 FDCAN 寄存器。Bus-off 后须保留硬件的恢复序列，不能调用。 */
static void reset_controller(void)
{
    RCC->APB1RSTR1 |= RCC_APB1RSTR1_FDCANRST;
    (void)RCC->APB1RSTR1;
    RCC->APB1RSTR1 &= ~RCC_APB1RSTR1_FDCANRST;
}

/** @brief 读已发布状态所在槽位。 @return 槽位编号。 */
static uint32_t status_index(void)
{
    return atomic_load_explicit(&s_status_index, memory_order_acquire);
}

/** @brief 发布完整状态。 @param index 写完的槽位。 */
static void publish_status(uint32_t index)
{
    atomic_store_explicit(&s_status_index, index, memory_order_release);
}

/** @brief 脱离总线并废弃当前会话。 @return 是否确认控制器进入 INIT。 */
static bool stop_controller(void)
{
    NVIC_DisableIRQ(FDCAN1_IT0_IRQn);
    can_port_disconnect();

    bool stopped = true;
    if (s_initialized)
    {
        FDCAN1->ILE = 0U;
        FDCAN1->IE = 0U;
        FDCAN1->CCCR |= FDCAN_CCCR_INIT;
        stopped = wait_cccr(FDCAN_CCCR_INIT, FDCAN_CCCR_INIT);
        if (!s_recovering && ((FDCAN1->IR & FDCAN_IR_BO) != 0U))
        {
            /* 停止可能抢在 bus-off ISR 之前，下一次启动仍须完成硬件恢复。 */
            s_needs_recovery = true;
        }
        if (stopped)
        {
            /* RM0440 §44.3.4：置 CCE 清空硬件 FIFO 和发送请求，保留 EML 状态。 */
            FDCAN1->CCCR |= FDCAN_CCCR_CCE;
            stopped = wait_cccr(FDCAN_CCCR_CCE, FDCAN_CCCR_CCE);
        }
        FDCAN1->IR = ALL_INTERRUPT_FLAGS;
    }
    NVIC_ClearPendingIRQ(FDCAN1_IT0_IRQn);

    s_running = false;
    s_recovering = false;
    s_detach_pending = false;
    s_tx_read = 0U;
    s_tx_count = 0U;
    s_tx_busy = 0U;
    fdcan_ring_reset(&s_ring);

    uint32_t const current = status_index();
    s_status[current ^ 1U] = s_status[current];
    s_status[current ^ 1U].state = CAN_STATE_STOPPED;
    publish_status(current ^ 1U);
    return stopped;
}

bool can_init(can_notify_fn_t notify)
{
    (void)stop_controller();
    /* RM0440 §44.3.3：APB 时钟不低于内核时钟，板级降级到 HSI 时禁止启动。 */
    if ((notify == NULL) || ((RCC->CR & RCC_CR_PLLRDY) == 0U) || ((RCC->PLLCFGR & RCC_PLLCFGR_PLLQEN) == 0U)
        || ((RCC->CFGR & RCC_CFGR_SWS) != RCC_CFGR_SWS_PLL)
        || ((RCC->CCIPR & RCC_CCIPR_FDCANSEL) != RCC_CCIPR_FDCANSEL_0))
    {
        return false;
    }

    RCC->APB1ENR1 |= RCC_APB1ENR1_FDCANEN;
    (void)RCC->APB1ENR1;
    reset_controller();
    if (!wait_cccr(FDCAN_CCCR_INIT, FDCAN_CCCR_INIT))
    {
        return false;
    }
    NVIC_SetPriority(FDCAN1_IT0_IRQn, IRQ_PRIORITY);
    s_notify = notify;
    s_initialized = true;
    return true;
}

can_capabilities_t const * can_capabilities(void)
{
    return &s_capabilities;
}

/** @brief 在 INIT/CCE 下配置时序。 @param p_config 已验证的时序。 @param tdco 发送延时补偿偏移。 */
static void program_timing(can_config_t const * p_config, uint32_t tdco)
{
    /* RM0440 §44.4.3、§44.4.7：各时序字段均编码为实际值减一。 */
    can_timing_t const * p_nominal = &p_config->nominal;
    FDCAN1->NBTP = ((p_nominal->brp - 1U) << FDCAN_NBTP_NBRP_Pos)
                 | ((p_nominal->prop_seg + p_nominal->phase_seg1 - 1U) << FDCAN_NBTP_NTSEG1_Pos)
                 | ((p_nominal->phase_seg2 - 1U) << FDCAN_NBTP_NTSEG2_Pos)
                 | ((p_nominal->sjw - 1U) << FDCAN_NBTP_NSJW_Pos);
    if ((p_config->modes & CAN_MODE_FD) != 0U)
    {
        can_timing_t const * p_data = &p_config->data;
        FDCAN1->TDCR = tdco << FDCAN_TDCR_TDCO_Pos;
        FDCAN1->DBTP = ((p_data->brp - 1U) << FDCAN_DBTP_DBRP_Pos)
                     | ((p_data->prop_seg + p_data->phase_seg1 - 1U) << FDCAN_DBTP_DTSEG1_Pos)
                     | ((p_data->phase_seg2 - 1U) << FDCAN_DBTP_DTSEG2_Pos)
                     | ((p_data->sjw - 1U) << FDCAN_DBTP_DSJW_Pos)
                     | ((tdco != 0U) ? FDCAN_DBTP_TDC : 0U);
    }
}

bool can_start(can_config_t const * p_config)
{
    uint32_t tdco;
    if (!stop_controller() || !s_initialized || !fdcan_validate_config(p_config, &tdco))
    {
        return false;
    }
    if (!s_needs_recovery)
    {
        /* 普通重启清掉 EML 与旧 LEC；bus-off 重启保留 RM0440 §44.4.13 的 129×11 位。 */
        reset_controller();
    }

    uint32_t cccr = FDCAN_CCCR_INIT | FDCAN_CCCR_CCE;
    if (!wait_cccr(FDCAN_CCCR_INIT, FDCAN_CCCR_INIT))
    {
        return false;
    }
    FDCAN1->CCCR = cccr;
    if (!wait_cccr(cccr, cccr))
    {
        return false;
    }

    uint32_t const modes = p_config->modes;
    bool const loopback = (modes & CAN_MODE_LOOPBACK) != 0U;
    if (loopback || ((modes & CAN_MODE_LISTEN_ONLY) != 0U))
    {
        /* RM0440 §44.3.4：MON 不对外驱动 ACK/错误帧，也用于内部回环。 */
        cccr |= FDCAN_CCCR_MON;
    }
    if (loopback)
    {
        cccr |= FDCAN_CCCR_TEST;
    }
    if ((modes & CAN_MODE_ONE_SHOT) != 0U)
    {
        cccr |= FDCAN_CCCR_DAR;
    }
    if ((modes & CAN_MODE_FD) != 0U)
    {
        cccr |= FDCAN_CCCR_FDOE | FDCAN_CCCR_BRSE;
    }
    /* ES0431 §2.15.1：EFBI 保持 0，避免集成结束的下降沿让 FD 接收失步。 */
    FDCAN1->CCCR = cccr;
    if (loopback)
    {
        FDCAN1->TEST = FDCAN_TEST_LBCK;
    }

    FDCAN_CONFIG->CKDIV = 0U; /* RM0440 §44.4.37：PDIV=0000，PLLQ /1。 */
    program_timing(p_config, tdco);
    FDCAN1->TSCC = 2U << FDCAN_TSCC_TSS_Pos; /* RM0440 §44.4.8：直接取 TIM3 CNT。 */
    /* RM0440 §44.4.19：无过滤表，标准帧进 FIFO0，扩展帧进 FIFO1，远程帧允许。
     * 两个 FIFO 均阻塞写入，RFxL 时丢弃新帧并保留已确认的队头。 */
    FDCAN1->RXGFC = 1U << FDCAN_RXGFC_ANFE_Pos;
    FDCAN1->TXBC = 0U; /* ES0431 §2.15.2：仅用 Tx FIFO，不混用专用缓冲。 */
    FDCAN1->ILS = 0U;
    FDCAN1->IR = ALL_INTERRUPT_FLAGS;

    if (!loopback)
    {
        can_port_connect(); /* INIT 期间 FDCAN_TX 保持隐性。 */
    }
    FDCAN1->CCCR = cccr & ~FDCAN_CCCR_INIT;
    if (!wait_cccr(FDCAN_CCCR_INIT, 0U))
    {
        (void)stop_controller();
        return false;
    }

    s_modes = modes;
    can_timing_t const * const p_nominal = &p_config->nominal;
    uint32_t const bit_clocks = p_nominal->brp
                              * (1U + p_nominal->prop_seg + p_nominal->phase_seg1 + p_nominal->phase_seg2);
    s_tx_hold_us = ((ERROR_RECOVERY_BITS * bit_clocks) / (CAN_FDCAN_CLOCK_HZ / 1000000U)) + 1U;
    s_tx_hold = false;
    s_recovering = s_needs_recovery;
    s_interrupts = RX_INTERRUPTS | FDCAN_IR_TEFN | STATUS_INTERRUPTS | PROTOCOL_INTERRUPTS;
    if ((modes & CAN_MODE_ONE_SHOT) != 0U)
    {
        /* 实测 DAR 的自动取消只置 TXBCF，不产生 TCF。该模式只有一帧在途，
         * 其结束即 FIFO 发空并产生 TFE，仲裁失败（没有协议错误中断）也由此上报。 */
        s_interrupts |= FDCAN_IR_TFE;
    }
    uint32_t const next = status_index() ^ 1U;
    s_status[next] = (can_status_t){ .state = s_recovering ? CAN_STATE_BUS_OFF : CAN_STATE_ERROR_ACTIVE };
    publish_status(next);
    /* 调试器断开时会清除 TRCENA，使计数停住，因此每次启动都重新开启。 */
    CoreDebug->DEMCR |= CoreDebug_DEMCR_TRCENA_Msk;
    DWT->CTRL |= DWT_CTRL_CYCCNTENA_Msk;
    atomic_store_explicit(&s_irq_max_cycles, 0U, memory_order_relaxed);
    atomic_store_explicit(&s_error_events_lost, 0U, memory_order_relaxed);
    s_running = true;
    NVIC_ClearPendingIRQ(FDCAN1_IT0_IRQn);
    if (s_recovering)
    {
        /* 恢复中的 11 位空闲序列会写假 LEC；只等 BO 下降沿。 */
        FDCAN1->IR = PROTOCOL_INTERRUPTS;
        NVIC_SetPendingIRQ(FDCAN1_IT0_IRQn);
    }
    FDCAN1->IE = s_recovering ? FDCAN_IR_BO : s_interrupts;
    FDCAN1->ILE = FDCAN_ILE_EINT0;
    NVIC_EnableIRQ(FDCAN1_IT0_IRQn);
    return true;
}

void can_stop(void)
{
    (void)stop_controller();
}

bool can_send(can_frame_t const * p_frame, uint32_t tag)
{
    uint32_t dlc;
    if (!s_running || ((s_modes & CAN_MODE_LISTEN_ONLY) != 0U) || !fdcan_tx_dlc(p_frame, s_modes, &dlc))
    {
        return false;
    }

    /* 单次发送模式每次只交给硬件一帧，见下方的禁发期。 */
    uint32_t const slots = ((s_modes & CAN_MODE_ONE_SHOT) != 0U) ? 1U : FDCAN_TX_SLOTS;

    /* 优先级 5 的 FDCAN ISR 与任务共用在途槽。较高优先级中断仍可运行。 */
    uint32_t const basepri = __get_BASEPRI();
    __set_BASEPRI_MAX(IRQ_PRIORITY << (8U - __NVIC_PRIO_BITS));
    __ISB();
    bool accepted = false;
    if (s_tx_hold && ((can_timestamp_us() - s_tx_failed_us) > s_tx_hold_us))
    {
        s_tx_hold = false;
    }
    if (!s_tx_hold && (s_status[status_index()].state != CAN_STATE_BUS_OFF) && ((FDCAN1->CCCR & FDCAN_CCCR_INIT) == 0U)
        && (s_tx_count < slots) && fdcan_ring_can_reserve_tx(&s_ring, s_tx_count))
    {
        /* RM0440 §44.3.6、§44.4.27：只写硬件 put index，且其软件完成槽已释放。 */
        uint32_t const fifo = FDCAN1->TXFQS;
        uint32_t const index = (fifo & FDCAN_TXFQS_TFQPI) >> FDCAN_TXFQS_TFQPI_Pos;
        uint32_t const bit = 1U << index;
        if (((fifo & FDCAN_TXFQS_TFFL) != 0U) && (index < FDCAN_TX_SLOTS) && ((s_tx_busy & bit) == 0U))
        {
            s_tx[index].frame = *p_frame;
            s_tx[index].tag = tag;
            s_tx[index].sent = false;
            s_tx_order[(s_tx_read + s_tx_count) % FDCAN_TX_SLOTS] = (uint8_t)index;
            ++s_tx_count;
            s_tx_busy |= bit;
            volatile uint32_t * const p_element = (volatile uint32_t *)(SRAMCAN_BASE + TX_BUFFERS_OFFSET)
                                               + (index * FDCAN_FRAME_WORDS);
            fdcan_encode_frame(p_element, p_frame, dlc, (uint8_t)index);
            __DMB(); /* 消息 RAM 与槽位写完后才交给 Tx handler。 */
            FDCAN1->TXBAR = bit;
            accepted = true;
        }
    }
    __set_BASEPRI(basepri);
    return accepted;
}

void fdcan_service_bus_off(void)
{
    if (s_detach_pending)
    {
        /* can_port_if 仅供所有者任务调用；硬件已在 INIT 且 TX 保持隐性。 */
        can_port_disconnect();
        s_detach_pending = false;
    }
}

bool can_receive(can_event_t * p_event)
{
    fdcan_service_bus_off();
    return (p_event != NULL) && fdcan_ring_pop(&s_ring, p_event);
}

void can_get_status(can_status_t * p_status)
{
    if (p_status != NULL)
    {
        /* 防止复制过程中被连续两次发布覆盖。NMI 也只会看到已发布的槽。 */
        uint32_t const primask = __get_PRIMASK();
        __disable_irq();
        *p_status = s_status[status_index()];
        __set_PRIMASK(primask);
    }
}

uint32_t fdcan_irq_max_cycles(void)
{
    return atomic_load_explicit(&s_irq_max_cycles, memory_order_relaxed);
}

uint32_t fdcan_error_events_lost(void)
{
    return atomic_load_explicit(&s_error_events_lost, memory_order_relaxed);
}

/** @brief 从 PSR 解析最严重的当前状态。 @param psr ISR 读得的协议状态。 @return CAN 状态。 */
static can_state_t controller_state(uint32_t psr)
{
    if ((psr & FDCAN_PSR_BO) != 0U)
    {
        return CAN_STATE_BUS_OFF;
    }
    if ((psr & FDCAN_PSR_EP) != 0U)
    {
        return CAN_STATE_ERROR_PASSIVE;
    }
    return ((psr & FDCAN_PSR_EW) != 0U) ? CAN_STATE_ERROR_WARNING : CAN_STATE_ERROR_ACTIVE;
}

/** @brief 发布状态变化或协议错误。 @param p_error 错误快照。 @param now 时间戳。 */
static void enqueue_error(can_error_t const * p_error, uint32_t now)
{
    uint32_t const limit = (p_error->protocol == CAN_ERROR_NONE) ? (FDCAN_EVENT_CAPACITY - s_tx_count)
                                                               : FDCAN_ORDINARY_LIMIT;
    can_event_t * const p_event = fdcan_ring_claim(&s_ring, limit);
    if (p_event == NULL)
    {
        uint32_t const lost = atomic_load_explicit(&s_error_events_lost, memory_order_relaxed);
        atomic_store_explicit(&s_error_events_lost, lost + 1U, memory_order_relaxed);
        return;
    }
    p_event->type = CAN_EVENT_ERROR;
    p_event->tag = 0U;
    p_event->timestamp_us = now;
    p_event->error = *p_error;
    fdcan_ring_publish(&s_ring);
}

/** @brief 截取 FIFO 的当前待处理范围。 @param status FIFO 状态字。 @return 读指针和帧数。 */
static fifo_cursor_t rx_cursor(uint32_t status)
{
    return (fifo_cursor_t){ .index = (status & FDCAN_RXF0S_F0GI) >> FDCAN_RXF0S_F0GI_Pos,
                            .count = status & FDCAN_RXF0S_F0FL };
}

/** @brief 取走当前批次的两个接收 FIFO。 @param fifo0 FIFO0 快照。 @param fifo1 FIFO1 快照。
 *  @param now 读完 FIFO 状态时的时间。 @param p_status 待发布状态。 */
static void drain_rx(fifo_cursor_t fifo0, fifo_cursor_t fifo1, uint32_t now, can_status_t * p_status)
{
    static uint32_t const offsets[] = { RX_FIFO0_OFFSET, RX_FIFO1_OFFSET };
    fifo_cursor_t cursors[] = { fifo0, fifo1 };
    volatile uint32_t * const acks[] = { &FDCAN1->RXF0A, &FDCAN1->RXF1A };

    /* 一次中断至多处理入口快照的 6 帧。新帧会重新置 RFxN，避免负载决定 ISR 时长。 */
    for (uint32_t left = fifo0.count + fifo1.count; left != 0U; --left)
    {
        volatile uint32_t const * const first = (volatile uint32_t const *)(SRAMCAN_BASE + offsets[0])
                                              + (cursors[0].index * FDCAN_FRAME_WORDS);
        volatile uint32_t const * const second = (volatile uint32_t const *)(SRAMCAN_BASE + offsets[1])
                                               + (cursors[1].index * FDCAN_FRAME_WORDS);
        uint32_t fifo = 0U;
        if ((cursors[0].count == 0U) || ((cursors[1].count != 0U)
            && ((uint16_t)(now - second[1]) > (uint16_t)(now - first[1]))))
        {
            fifo = 1U;
        }
        can_event_t * const p_event = fdcan_ring_claim(&s_ring, FDCAN_ORDINARY_LIMIT);
        if (p_event != NULL)
        {
            uint16_t const captured = fdcan_decode_frame((fifo == 0U) ? first : second, &p_event->frame);
            p_event->type = CAN_EVENT_RECEIVED;
            p_event->tag = 0U;
            p_event->timestamp_us = fdcan_extend_timestamp(now, captured);
            fdcan_ring_publish(&s_ring);
        }
        else
        {
            ++p_status->rx_dropped;
        }
        fifo_cursor_t * const p_cursor = &cursors[fifo];
        /* RM0440 §44.3.7：读完数据才确认槽位，防止硬件复用时覆盖。 */
        *acks[fifo] = p_cursor->index;
        p_cursor->index = (p_cursor->index + 1U) % 3U;
        --p_cursor->count;
    }
}

/** @brief 合并 Tx Event FIFO 与 DAR 完成结果。 @param tefs Tx Event FIFO 状态。
 *  @param now 当前时间。 @param p_status 待发布状态。 */
static void drain_tx(uint32_t tefs, uint32_t now, can_status_t * p_status)
{
    uint32_t index = (tefs & FDCAN_TXEFS_EFGI) >> FDCAN_TXEFS_EFGI_Pos;
    for (uint32_t left = tefs & FDCAN_TXEFS_EFFL; left != 0U; --left)
    {
        volatile uint32_t const * const p_event = (volatile uint32_t const *)(SRAMCAN_BASE + TX_EVENTS_OFFSET)
                                                 + (index * TX_EVENT_WORDS);
        uint32_t const info = p_event[1];
        uint32_t const marker = info >> FDCAN_ELEMENT_MARKER_SHIFT;
        s_tx[marker].timestamp_us = fdcan_extend_timestamp(now, (uint16_t)info);
        s_tx[marker].sent = true;
        FDCAN1->TXEFA = index;
        index = (index + 1U) % FDCAN_TX_SLOTS;
    }

    uint32_t failed = 0U;
    if ((s_modes & CAN_MODE_ONE_SHOT) != 0U)
    {
        /* 先采样 CF，再采样 TO，以免把同时置位的成功帧归为取消。 */
        uint32_t const adding = FDCAN1->TXBAR;
        uint32_t const cancelled = FDCAN1->TXBCF;
        failed = fdcan_dar_failed(adding, cancelled, FDCAN1->TXBTO);
    }
    while (s_tx_count != 0U)
    {
        uint32_t const slot = s_tx_order[s_tx_read];
        tx_slot_t const * const p_tx = &s_tx[slot];
        if (!p_tx->sent && ((failed & (1U << slot)) == 0U))
        {
            break;
        }

        /* 每笔请求已预留一席；完成前槽位不可复用，硬件 Tx Event FIFO 同样不会溢出。 */
        can_event_t * const p_event = fdcan_ring_claim(&s_ring, FDCAN_EVENT_CAPACITY);
        p_event->type = p_tx->sent ? CAN_EVENT_SENT : CAN_EVENT_SEND_FAILED;
        p_event->tag = p_tx->tag;
        p_event->timestamp_us = p_tx->sent ? p_tx->timestamp_us : now;
        p_event->frame = p_tx->frame;
        if (!p_tx->sent)
        {
            /* 实测（TEC 与失败数对照）：DAR 模式下，在上一帧的错误恢复期内提交的帧
             * 不上总线就被取消，因此等恢复期结束才接受下一帧。 */
            ++p_status->tx_failed;
            s_tx_failed_us = now;
            s_tx_hold = true;
        }
        --s_tx_count;
        s_tx_busy &= ~(1U << slot);
        s_tx_read = (s_tx_read + 1U) % FDCAN_TX_SLOTS;
        fdcan_ring_publish(&s_ring);
    }
}

/** @brief 记录 IRQ（含回调）的最大执行周期数。 @param entry 入口周期计数。 */
static void record_irq_cycles(uint32_t entry)
{
    uint32_t const elapsed = DWT->CYCCNT - entry;
    if (elapsed > atomic_load_explicit(&s_irq_max_cycles, memory_order_relaxed))
    {
        atomic_store_explicit(&s_irq_max_cycles, elapsed, memory_order_relaxed);
    }
}

void FDCAN1_IT0_IRQHandler(void)
{
    uint32_t const entry = DWT->CYCCNT;
    uint32_t const flags = FDCAN1->IR & FDCAN1->IE;
    FDCAN1->IR = flags; /* RM0440 §44.4.15：先 W1C，处理期间的新标志应重进 ISR。 */
    if (!s_running || ((flags == 0U) && !s_recovering))
    {
        record_irq_cycles(entry);
        return;
    }

    /* RM0440 §44.4.12–13：唯有 ISR 读取 PSR（将 LEC/DLEC 置 7）及 ECR（清 CEL）。
     * 每段只锁存最后一码，RFxL 也只锁存一次；屏蔽期间合并的硬件事件无法逐项还原。 */
    uint32_t const psr = FDCAN1->PSR;
    uint32_t const ecr = FDCAN1->ECR;
    can_state_t const state = controller_state(psr);
    bool const was_recovering = s_recovering;
    if (was_recovering)
    {
        if (state == CAN_STATE_BUS_OFF)
        {
            record_irq_cycles(entry);
            return;
        }
        s_needs_recovery = false;
        s_recovering = false;
        FDCAN1->IR = PROTOCOL_INTERRUPTS;
        FDCAN1->IE = s_interrupts;
    }

    uint32_t const previous = status_index();
    uint32_t const next = previous ^ 1U;
    can_status_t * const p_status = &s_status[next];
    *p_status = s_status[previous];
    bool const state_changed = state != p_status->state;
    p_status->state = state;
    p_status->rx_errors = ((ecr & FDCAN_ECR_RP) != 0U) ? 128U : ((ecr & FDCAN_ECR_REC) >> FDCAN_ECR_REC_Pos);
    p_status->tx_errors = ecr & FDCAN_ECR_TEC;
    p_status->rx_dropped += ((flags & FDCAN_IR_RF0L) != 0U) ? 1U : 0U;
    p_status->rx_dropped += ((flags & FDCAN_IR_RF1L) != 0U) ? 1U : 0U;

    bool const bus_off = state == CAN_STATE_BUS_OFF;
    if (bus_off)
    {
        /* RM0440 §44.4.13：硬件已置 INIT，TX 为隐性。直到所有者显式重启都不退出 INIT。 */
        FDCAN1->IE = 0U;
        s_needs_recovery = true;
        s_detach_pending = (s_modes & CAN_MODE_LOOPBACK) == 0U;
        s_tx_count = 0U;
        s_tx_busy = 0U;
        ++p_status->bus_off_count;
    }

    can_error_type_t const lec = was_recovering ? CAN_ERROR_NONE : fdcan_decode_lec(psr & FDCAN_PSR_LEC);
    can_error_type_t const dlec = was_recovering ? CAN_ERROR_NONE : fdcan_decode_lec((psr & FDCAN_PSR_DLEC) >> FDCAN_PSR_DLEC_Pos);
    bool const report_protocol = ((s_modes & CAN_MODE_BUS_ERRORS) != 0U)
                              && ((lec != CAN_ERROR_NONE) || (dlec != CAN_ERROR_NONE));
    uint32_t const old_head = atomic_load_explicit(&s_ring.head, memory_order_relaxed);
    fifo_cursor_t fifo0 = { 0U, 0U };
    fifo_cursor_t fifo1 = { 0U, 0U };
    if ((flags & RX_INTERRUPTS) != 0U)
    {
        fifo0 = rx_cursor(FDCAN1->RXF0S);
        fifo1 = rx_cursor(FDCAN1->RXF1S);
    }
    bool const tx_work = !bus_off && (((flags & FDCAN_IR_TEFN) != 0U)
                                   || ((s_modes & CAN_MODE_ONE_SHOT) != 0U));
    uint32_t const tefs = tx_work ? FDCAN1->TXEFS : 0U;
    if (state_changed || report_protocol || tx_work || (fifo0.count != 0U) || (fifo1.count != 0U))
    {
        uint32_t const now = can_timestamp_us();
        can_error_t error = {
            .state = state,
            .protocol = CAN_ERROR_NONE,
            .transmitting = (psr & FDCAN_PSR_ACT) == FDCAN_PSR_ACT,
            .rx_errors = (uint8_t)p_status->rx_errors,
            .tx_errors = (uint8_t)p_status->tx_errors,
        };
        if (state_changed)
        {
            enqueue_error(&error, now);
        }
        if (tx_work)
        {
            drain_tx(tefs, now, p_status);
        }
        if (report_protocol && (lec != CAN_ERROR_NONE))
        {
            error.protocol = lec;
            enqueue_error(&error, now);
        }
        if (report_protocol && (dlec != CAN_ERROR_NONE))
        {
            error.protocol = dlec;
            error.in_data_phase = true;
            enqueue_error(&error, now);
        }
        if ((fifo0.count != 0U) || (fifo1.count != 0U))
        {
            drain_rx(fifo0, fifo1, now, p_status);
        }
    }
    if (lec != CAN_ERROR_NONE)
    {
        ++p_status->protocol_errors[lec];
    }
    if (dlec != CAN_ERROR_NONE)
    {
        ++p_status->protocol_errors[dlec];
    }
    publish_status(next);
    if (bus_off || (old_head != atomic_load_explicit(&s_ring.head, memory_order_relaxed)))
    {
        s_notify();
    }
    record_irq_cycles(entry);
}
