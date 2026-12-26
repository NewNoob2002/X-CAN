/*
 * CAN 所有者任务与 USB 回调的绑定。M2 由本任务同时处理两个方向，
 * M3 再把 CAN→主机拆到 usb_tx 任务。
 */
#include "can_task.h"

#include <stdatomic.h>
#include <string.h>

#include "can_if.h"
#include "ctrl_proto.h"
#include "gs_usb.h"
#include "osal_if.h"
#include "usb_can_link.h"
#include "usb_if.h"
#include "version.h"

static gs_usb_t s_gs;
static usb_can_link_t s_link;
static ctrl_proto_info_t s_info; /* 创建任务后不再改变 */
static bool s_usb_enabled;

/* system 任务写、USB 中断读；各字段独立，无需整体一致。 */
static _Atomic uint32_t s_uptime_ms;
static _Atomic uint32_t s_log_dropped;
static atomic_bool s_termination_on;

/* USB 中断与本任务写、system 任务读。 */
static atomic_bool s_usb_ready;
static atomic_bool s_usb_init_failed;
static _Atomic uint32_t s_usb_changes;

_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_ACTIVE == (uint32_t)CAN_STATE_ERROR_ACTIVE, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_WARNING == (uint32_t)CAN_STATE_ERROR_WARNING, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_ERROR_PASSIVE == (uint32_t)CAN_STATE_ERROR_PASSIVE, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_BUS_OFF == (uint32_t)CAN_STATE_BUS_OFF, "state");
_Static_assert(CTRL_PROTO_CAN_STATE_STOPPED == (uint32_t)CAN_STATE_STOPPED, "state");

static void collect_status(ctrl_proto_status_t * p_status)
{
    can_status_t can;
    can_get_status(&can);

    *p_status = (ctrl_proto_status_t){
        .uptime_ms = atomic_load(&s_uptime_ms),
        .b_termination_on = atomic_load(&s_termination_on),
        .b_clock_fault = false, /* 时钟降级时 USB 不启动，能应答即说明时钟正常 */
        .can_state = (uint8_t)can.state,
        .can_rx_dropped = can.rx_dropped,
        .usb_rx_rejected = gs_usb_rejected_frame_count(&s_gs),
        .log_dropped = atomic_load(&s_log_dropped),
    };
}

static bool on_control(usb_control_request_t const * p_request, uint8_t * p_data,
                       uint32_t * p_length)
{
    if (p_request->interface_number == (uint8_t)USB_INTERFACE_CAN)
    {
        bool const accepted = gs_usb_on_control(&s_gs, p_request, p_data, p_length);

        if (accepted && !p_request->device_to_host)
        {
            osal_notify_from_isr(OSAL_TASK_CAN); /* 可能登记了启停请求 */
        }
        return accepted;
    }

    ctrl_proto_status_t status;
    collect_status(&status);
    /* M3-3 接入 can_diag 后再传入诊断快照并在 s_info.capabilities 置 CAN_DIAG 位。 */
    return ctrl_proto_on_control(p_request, p_data, p_length, &s_info, &status, NULL);
}

static void on_ready(bool ready)
{
    usb_can_link_on_ready(&s_link, ready);
    atomic_store(&s_usb_ready, ready);
    (void)atomic_fetch_add(&s_usb_changes, 1U);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

static void on_bulk_received(uint32_t length)
{
    usb_can_link_on_bulk_received(&s_link, length);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

static void on_bulk_sent(void)
{
    usb_can_link_on_bulk_sent(&s_link);
    osal_notify_from_isr(OSAL_TASK_CAN);
}

static void can_task(void * p_argument)
{
    static usb_callbacks_t const callbacks = {
        .on_control = on_control,
        .on_ready = on_ready,
        .on_bulk_received = on_bulk_received,
        .on_bulk_sent = on_bulk_sent,
    };

    (void)p_argument;

    /* 在任务内启动：此时调度器已运行，USB 中断可以安全地通知任务。 */
    if (s_usb_enabled && !usb_init(&callbacks))
    {
        atomic_store(&s_usb_init_failed, true);
    }

    for (;;)
    {
        osal_notify_wait(usb_can_link_step(&s_link));
    }
}

void can_task_create(uint32_t const p_unique_id[3], bool usb_enabled)
{
    s_info = (ctrl_proto_info_t){
        .fw_major = XCAN_FW_VERSION_MAJOR,
        .fw_minor = XCAN_FW_VERSION_MINOR,
        .fw_patch = XCAN_FW_VERSION_PATCH,
        .hw_revision = XCAN_HW_REVISION,
        .capabilities = 0U,
    };
    _Static_assert(sizeof(s_info.device_id) == 3U * sizeof(uint32_t), "device id length");
    (void)memcpy(s_info.device_id, p_unique_id, sizeof(s_info.device_id));
    s_usb_enabled = usb_enabled;

    gs_usb_init(&s_gs);
    usb_can_link_init(&s_link, &s_gs);
    osal_task_create(OSAL_TASK_CAN, can_task);
}

void can_task_publish_health(can_task_health_t const * p_health)
{
    atomic_store(&s_uptime_ms, p_health->uptime_ms);
    atomic_store(&s_log_dropped, p_health->log_dropped);
    atomic_store(&s_termination_on, p_health->termination_on);
}

void can_task_usb_state(can_task_usb_state_t * p_state)
{
    p_state->changes = atomic_load(&s_usb_changes);
    p_state->ready = atomic_load(&s_usb_ready);
    p_state->init_failed = atomic_load(&s_usb_init_failed);
}
