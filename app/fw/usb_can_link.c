#include "usb_can_link.h"

#include <string.h>

#include "can_if.h"
#include "osal_if.h"

typedef enum
{
    BUS_USABLE,
    BUS_RECOVERING,
    BUS_OFF_LATCHED,
} bus_phase_t;

void usb_can_link_init(usb_can_link_t * p_link, gs_usb_t * p_gs)
{
    (void)memset(p_link, 0, sizeof(*p_link));
    p_link->p_gs = p_gs;
    atomic_init(&p_link->rx_activity, false);
    atomic_init(&p_link->tx_activity, false);
    can_diag_init(&p_link->diag);
}

void usb_can_link_on_ready(usb_can_link_t * p_link, bool ready)
{
    p_link->ready = ready;
    if (!ready)
    {
        /* 驱动已归还两个缓冲且不会再回调；未取走的接收一并作废。 */
        p_link->rx_posted = false;
        p_link->tx_posted = false;
        p_link->rx_length = 0U;
        ++p_link->epoch;
    }
    gs_usb_on_ready(p_link->p_gs, ready);
}

void usb_can_link_on_bulk_received(usb_can_link_t * p_link, uint32_t length)
{
    p_link->rx_posted = false;
    p_link->rx_length = length;
    p_link->rx_request_seq = gs_usb_requested_seq(p_link->p_gs);
}

void usb_can_link_on_bulk_sent(usb_can_link_t * p_link)
{
    p_link->tx_posted = false;
}

static uint32_t current_epoch(usb_can_link_t const * p_link)
{
    osal_critical_enter();
    uint32_t const epoch = p_link->epoch;
    osal_critical_exit();
    return epoch;
}

/**
 * @brief 取走已完成的接收。必须在 gs_usb_process_control() 之前调用：此时已取到的帧，
 *        其之前的 MODE 请求一定能在本轮被应用；之后到达的帧留到下一轮。
 */
static void take_received(usb_can_link_t * p_link)
{
    osal_critical_enter();
    if (p_link->rx_length != 0U)
    {
        p_link->held_length = p_link->rx_length;
        p_link->held_epoch = p_link->epoch;
        p_link->held_request_seq = p_link->rx_request_seq;
        p_link->held_was_busy = false;
        p_link->held_rejected = false;
        p_link->rx_length = 0U;
    }
    osal_critical_exit();
}

/** @brief 区分同为 BUS_OFF 的锁定期和显式重启后的硬件恢复期。 @return 当前阶段。 */
static bus_phase_t bus_phase(void)
{
    can_status_t status;
    can_get_status(&status);
    if (status.state != CAN_STATE_BUS_OFF)
    {
        return BUS_USABLE;
    }
    return (status.bus_off_count == 0U) ? BUS_RECOVERING : BUS_OFF_LATCHED;
}

/** @brief 主机→CAN 方向。 @param p_link 链路。 @param phase 总线阶段。 */
static void host_to_can(usb_can_link_t * p_link, bus_phase_t phase)
{
    if (p_link->held_length == 0U)
    {
        return;
    }

    /* 启停前已经到达的旧帧作废，紧随 START 到达的新帧仍可在本轮使用。 */
    if ((p_link->held_epoch != current_epoch(p_link)) || (phase == BUS_OFF_LATCHED)
        || (p_link->held_request_seq != gs_usb_requested_seq(p_link->p_gs)))
    {
        p_link->held_length = 0U;
        return;
    }
    if (p_link->held_rejected || ((phase == BUS_RECOVERING) && p_link->held_was_busy))
    {
        return;
    }

    gs_usb_tx_result_t const result = gs_usb_submit_host_frame(p_link->p_gs, p_link->rx_buffer,
                                                              p_link->held_length);
    p_link->held_was_busy = result == GS_USB_TX_BUSY;
    p_link->held_rejected = result == GS_USB_TX_REJECTED;
    if (result == GS_USB_TX_OK)
    {
        p_link->held_length = 0U;
    }
}

/** @brief 先登记诊断和活动，再编码事件。 @param p_link 链路。 @return 编码后的帧长。 */
static uint32_t encode_can_event(usb_can_link_t * p_link)
{
    can_event_t event;
    if (!can_receive(&event))
    {
        return 0U;
    }
    can_diag_on_event(&p_link->diag, &event);
    if (event.type == CAN_EVENT_RECEIVED)
    {
        atomic_store_explicit(&p_link->rx_activity, true, memory_order_relaxed);
    }
    else if (event.type == CAN_EVENT_SENT)
    {
        atomic_store_explicit(&p_link->tx_activity, true, memory_order_relaxed);
    }
    uint32_t length = 0U;
    (void)gs_usb_encode_event(p_link->p_gs, &event, p_link->tx_buffer,
                              sizeof(p_link->tx_buffer), &length);
    return length;
}

/** @brief CAN→主机方向。 */
static void can_to_host(usb_can_link_t * p_link)
{
    osal_critical_enter();
    bool const ready = p_link->ready;
    bool const posted = p_link->tx_posted;
    uint32_t const epoch = p_link->epoch;
    osal_critical_exit();

    uint32_t const session = gs_usb_session(p_link->p_gs);

    /* 断开或重启前编码的帧不得发给新会话。 */
    if ((p_link->tx_length != 0U)
        && ((p_link->tx_epoch != epoch) || (p_link->tx_session != session)))
    {
        p_link->tx_length = 0U;
    }
    if (!ready || posted)
    {
        return;
    }
    if (p_link->tx_length == 0U)
    {
        uint32_t const min_cap = gs_usb_max_frame_length(p_link->p_gs);

        /* 取事件前先检查容量，避免取出事件后无法编码而丢失。 */
        if ((min_cap == 0U) || (sizeof(p_link->tx_buffer) < min_cap))
        {
            return;
        }

        uint32_t length = 0U;
        if ((p_link->held_length != 0U) && p_link->held_rejected)
        {
            (void)gs_usb_encode_rejected_echo(p_link->p_gs, p_link->rx_buffer, p_link->held_length,
                                              p_link->tx_buffer, sizeof(p_link->tx_buffer), &length);
            p_link->held_length = 0U;
        }
        if (length == 0U)
        {
            length = encode_can_event(p_link);
        }
        if (length == 0U)
        {
            return;
        }
        p_link->tx_length = length;
        p_link->tx_epoch = epoch;
        p_link->tx_session = session;
    }

    /* 在同一临界区内提交并置 tx_posted，完成回调不可能早于置位。 */
    osal_critical_enter();
    if (p_link->ready && (p_link->tx_epoch == p_link->epoch)
        && usb_bulk_send(p_link->tx_buffer, p_link->tx_length))
    {
        p_link->tx_posted = true;
        p_link->tx_length = 0U;
    }
    osal_critical_exit();
}

/** @brief 上一帧处理完且未挂接收时重新接收；不挂接收即对主机反压。 */
static bool post_receive(usb_can_link_t * p_link)
{
    bool failed = false;

    if (p_link->held_length != 0U)
    {
        return false;
    }

    osal_critical_enter();
    if (p_link->ready && !p_link->rx_posted && (p_link->rx_length == 0U))
    {
        p_link->rx_posted = usb_bulk_receive(p_link->rx_buffer, sizeof(p_link->rx_buffer));
        failed = !p_link->rx_posted;
    }
    osal_critical_exit();
    return failed;
}

/** @brief 发布计数与窗口的整块快照。 @param p_link 链路。 @param session 当前会话。
 *  @param now_us 当前时间戳。 */
static void publish_diag(usb_can_link_t * p_link, uint32_t session, uint32_t now_us)
{
    can_diag_stats_t stats;
    can_diag_get_stats(&p_link->diag, now_us, &stats);
    p_link->diag_us = now_us;
    osal_critical_enter();
    p_link->diag_session = session;
    p_link->diag_snapshot = stats;
    osal_critical_exit();
}

/** @brief 在消费新会话的首个事件之前切换统计。 @param p_link 链路。 @param session 当前会话。 */
static void switch_diag_session(usb_can_link_t * p_link, uint32_t session)
{
    uint32_t const now_us = can_timestamp_us();
    can_config_t config;
    if (gs_usb_active_config(p_link->p_gs, &config))
    {
        can_diag_reset(&p_link->diag, &config, can_capabilities()->clock_hz, now_us);
    }
    else
    {
        can_diag_stop(&p_link->diag);
    }
    publish_diag(p_link, session, now_us);
}

uint32_t usb_can_link_step(usb_can_link_t * p_link)
{
    take_received(p_link);
    gs_usb_process_control(p_link->p_gs);
    uint32_t const session = gs_usb_session(p_link->p_gs);
    if (session != p_link->diag_session)
    {
        switch_diag_session(p_link, session);
    }

    bus_phase_t const phase = bus_phase();
    host_to_can(p_link, phase);
    can_to_host(p_link);
    bool const receive_failed = (phase != BUS_OFF_LATCHED) && post_receive(p_link);

    uint32_t const now_us = can_timestamp_us();
    uint32_t elapsed = now_us - p_link->diag_us;
    if (elapsed >= CAN_DIAG_BUCKET_US)
    {
        publish_diag(p_link, session, now_us);
        elapsed = 0U;
    }

    /* 恢复靠 FDCAN 事件唤醒；已拒绝的帧靠 USB IN 完成唤醒。普通反压可短时重试。 */
    bool const retry = receive_failed || (p_link->tx_length != 0U)
                    || ((p_link->held_length != 0U) && p_link->held_was_busy && (phase == BUS_USABLE));
    uint32_t const diag_wait_ms = (CAN_DIAG_BUCKET_US - elapsed + 999U) / 1000U;
    return retry ? USB_CAN_LINK_RETRY_MS : diag_wait_ms;
}

void usb_can_link_diag_stats(usb_can_link_t const * p_link, can_diag_stats_t * p_stats)
{
    /* USB ISR 不会被所有者任务抢占。切换进行中不返回前一会话的统计。 */
    *p_stats = (p_link->diag_session == gs_usb_session(p_link->p_gs))
             ? p_link->diag_snapshot : (can_diag_stats_t){ 0 };
}

void usb_can_link_take_activity(usb_can_link_t * p_link, bool * p_rx, bool * p_tx)
{
    *p_rx = atomic_exchange_explicit(&p_link->rx_activity, false, memory_order_relaxed);
    *p_tx = atomic_exchange_explicit(&p_link->tx_activity, false, memory_order_relaxed);
}
