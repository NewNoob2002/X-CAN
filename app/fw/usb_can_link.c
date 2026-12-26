#include "usb_can_link.h"

#include <string.h>

#include "can_if.h"
#include "osal_if.h"

void usb_can_link_init(usb_can_link_t * p_link, gs_usb_t * p_gs)
{
    (void)memset(p_link, 0, sizeof(*p_link));
    p_link->p_gs = p_gs;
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
        p_link->held_was_busy = false;
        p_link->rx_length = 0U;
    }
    osal_critical_exit();
}

/** @brief 主机→CAN 方向。 */
static void host_to_can(usb_can_link_t * p_link)
{
    if (p_link->held_length == 0U)
    {
        return;
    }

    /*
     * 断开前收到的帧丢弃。已经 BUSY 过的帧若跨越了重启，属于旧会话；
     * 尚未提交过的帧可能紧随 START 到达，丢弃会泄漏主机的发送槽。
     */
    if ((p_link->held_epoch != current_epoch(p_link))
        || (p_link->held_was_busy && (p_link->held_session != gs_usb_session(p_link->p_gs))))
    {
        p_link->held_length = 0U;
        return;
    }

    if (gs_usb_submit_host_frame(p_link->p_gs, p_link->rx_buffer, p_link->held_length)
        == GS_USB_TX_BUSY)
    {
        p_link->held_was_busy = true;
        p_link->held_session = gs_usb_session(p_link->p_gs);
    }
    else
    {
        p_link->held_length = 0U;
    }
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

        can_event_t event;

        if (!can_receive(&event))
        {
            return;
        }

        uint32_t length = 0U;

        if (!gs_usb_encode_event(p_link->p_gs, &event, p_link->tx_buffer,
                                 sizeof(p_link->tx_buffer), &length))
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

uint32_t usb_can_link_step(usb_can_link_t * p_link)
{
    take_received(p_link);
    gs_usb_process_control(p_link->p_gs);
    host_to_can(p_link);
    can_to_host(p_link);
    bool const receive_failed = post_receive(p_link);

    /* 其余情况都有回调唤醒任务：接收完成、发送完成、可用状态变化和控制请求。 */
    bool const retry = receive_failed || (p_link->held_length != 0U) || (p_link->tx_length != 0U);

    return retry ? USB_CAN_LINK_RETRY_MS : OSAL_WAIT_FOREVER;
}
