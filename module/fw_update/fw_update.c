#include "fw_update.h"

#include "byte_order.h"
#include "crc_if.h"
#include "flash_if.h"

#include <stdatomic.h>
#include <string.h>

#define FW_BLOCK_LEN   128U
#define FW_INFO_LEN    40U
#define FW_STATUS_LEN  16U
#define FW_BEGIN_LEN   8U

enum
{
    REQ_GET_INFO = 0x01,
    REQ_GET_STATUS = 0x02,
    REQ_FW_BEGIN = 0x10,
    REQ_FW_DATA = 0x11,
    REQ_FW_FINISH = 0x12,
    REQ_FW_ABORT = 0x13,
    REQ_CFG_READ = 0x20,
    REQ_CFG_WRITE = 0x21,
    REQ_REBOOT = 0x30
};

typedef enum
{
    STATE_IDLE = 0,
    STATE_RECEIVING = 1,
    STATE_DONE = 2,
    STATE_FAILED = 3
} update_state_t;

typedef enum
{
    ERROR_NONE = 0,
    ERROR_ERASE = 1,
    ERROR_PROGRAM = 2,
    ERROR_LENGTH = 3,
    ERROR_CRC = 4,
    ERROR_IMAGE = 5,
    ERROR_CONFIG_WRITE = 6,
    ERROR_CONFIG_CONTENT = 7,
    ERROR_ABORTED = 8
} update_error_t;

enum
{
    GATE_SNAPSHOT = 1U << 0,
    GATE_BUSY = 1U << 1,
    GATE_ACTIVE = 1U << 2,
    GATE_DISCONNECT = 1U << 3
};

typedef struct
{
    update_state_t state;
    update_error_t error;
    uint32_t received;
    uint32_t size;
    uint32_t next_block;
    image_version_t app_version;
    bool b_app_valid;
    bool b_config_valid;
    uint8_t config[FW_UPDATE_CONFIG_LEN];
} update_snapshot_t;

typedef struct
{
    uint8_t request;
    uint16_t value;
    uint16_t length;
    _Alignas(FLASH_PROGRAM_UNIT) uint8_t data[FW_BLOCK_LEN];
} update_mailbox_t;

_Static_assert(ATOMIC_INT_LOCK_FREE == 2, "USB handoff requires lock-free atomics");
_Static_assert(FW_BLOCK_LEN <= USB_CONTROL_DATA_MAX, "Firmware block exceeds EP0 buffer");
_Static_assert(FW_INFO_LEN <= USB_CONTROL_DATA_MAX, "Info exceeds EP0 buffer");
_Static_assert(FW_STATUS_LEN <= USB_CONTROL_DATA_MAX, "Status exceeds EP0 buffer");
_Static_assert(FW_UPDATE_CONFIG_LEN <= FW_BLOCK_LEN, "Config exceeds mailbox buffer");
_Static_assert((FW_BLOCK_LEN % FLASH_PROGRAM_UNIT) == 0U, "Block programming alignment");
_Static_assert((FLASH_APP_SIZE % FLASH_PAGE_SIZE) == 0U, "App partition page alignment");

/*
 * 单核，仅 USB 中断生产，主循环消费；两者均不可重入。
 * 1. 中断仅在空闲时写 mailbox，先复制全部载荷，再 release 置 BUSY。
 *    主循环 acquire 后才读取。BUSY 保持到操作完成，期间中断不得覆盖载荷。
 * 2. 主循环仅写未发布的快照，并用同一原子操作发布索引和 BUSY 的变化。
 *    中断一次 acquire 读取控制字，使用其中的索引和忙状态。中断未返回时主循环
 *    无法重用该缓冲，所以 GET_STATUS 各字段来自同一发布点，且中断无需等待。
 * 3. 主循环用 CAS 置 ACTIVE 领取工作。此前的断开取消待处理请求；此后的断开
 *    只置 DISCONNECT，已经领取的操作先完成（包括跨轮次的擦除或配置写入）。
 *    发布结果保留 DISCONNECT，切换到中止操作前后始终拒绝新的 OUT 请求。
 */
static atomic_uint s_gate;
static update_snapshot_t s_snapshots[2];
static update_mailbox_t s_mailbox;
static fw_update_params_t s_params;
static uint32_t s_erase_address;
static uint32_t s_expected_crc;

void
fw_update_init (fw_update_params_t const * p_params)
{
    s_params = *p_params;
    s_snapshots[0] = (update_snapshot_t){
        .app_version = p_params->app_version,
        .b_app_valid = p_params->b_app_valid
    };
    update_snapshot_t * p_snapshot = &s_snapshots[0];
    p_snapshot->b_config_valid = s_params.config_read(p_snapshot->config);
    if (!p_snapshot->b_config_valid)
    {
        memset(p_snapshot->config, 0, sizeof(p_snapshot->config));
    }
    atomic_init(&s_gate, 0U);
}

/**
 * @brief 以单一发布点的快照编码 IN 应答，由 USB 中断调用。
 * @param p_request USB 请求。
 * @param[out] p_data USB 控制传输缓冲。
 * @param[out] p_length 返回字节数。
 * @param gate 请求到达时的控制字。
 * @return 请求有效时为 true。
 */
static bool
reply_in (usb_control_request_t const * p_request,
          uint8_t * p_data,
          uint32_t * p_length,
          unsigned int gate)
{
    if ((0U != p_request->value) || ((0U != p_request->length) && (NULL == p_data)))
    {
        return false;
    }

    update_snapshot_t const * p_snapshot = &s_snapshots[gate & GATE_SNAPSHOT];
    uint8_t payload[FW_INFO_LEN] = { 0U };
    uint8_t const * p_payload = payload;
    uint32_t length;
    switch (p_request->request)
    {
        case REQ_GET_INFO:
            byte_order_store_le16(&payload[0], 1U);
            payload[2] = s_params.boot_major;
            payload[3] = s_params.boot_minor;
            payload[4] = s_params.boot_patch;
            payload[5] = (s_params.b_development_key ? 1U : 0U)
                       | (p_snapshot->b_app_valid ? 2U : 0U)
                       | (p_snapshot->b_config_valid ? 4U : 0U);
            byte_order_store_le16(&payload[6], FW_BLOCK_LEN);
            byte_order_store_le32(&payload[8], FLASH_APP_SIZE);
            if (p_snapshot->b_app_valid)
            {
                payload[12] = p_snapshot->app_version.major;
                payload[13] = p_snapshot->app_version.minor;
                byte_order_store_le16(&payload[14], p_snapshot->app_version.revision);
                byte_order_store_le32(&payload[16], p_snapshot->app_version.build);
            }
            payload[20] = s_params.boot_reason;
            memcpy(&payload[28], s_params.device_id, FW_UPDATE_UID_LEN);
            length = FW_INFO_LEN;
            break;

        case REQ_GET_STATUS:
            payload[0] = (uint8_t)p_snapshot->state;
            payload[1] = ((GATE_BUSY | GATE_DISCONNECT) & gate) != 0U ? 1U : 0U;
            payload[2] = (uint8_t)p_snapshot->error;
            byte_order_store_le32(&payload[4], p_snapshot->received);
            byte_order_store_le32(&payload[8], p_snapshot->size);
            byte_order_store_le32(&payload[12], p_snapshot->next_block);
            length = FW_STATUS_LEN;
            break;

        case REQ_CFG_READ:
            p_payload = p_snapshot->config;
            length = FW_UPDATE_CONFIG_LEN;
            break;

        default:
            return false;
    }

    length = (p_request->length < length) ? p_request->length : length;
    if (0U != length)
    {
        memcpy(p_data, p_payload, length);
    }
    *p_length = length;
    return true;
}

/**
 * @brief 校验 OUT 请求的协议约束，由 USB 中断调用。
 * @param p_request USB 请求。
 * @param p_data OUT 传输载荷，零字节时允许为空。
 * @param p_snapshot 已发布的升级进度。
 * @return 请求可登记时为 true。
 */
static bool
valid_out (usb_control_request_t const * p_request,
           uint8_t const * p_data,
           update_snapshot_t const * p_snapshot)
{
    uint16_t value = p_request->value;
    uint16_t length = p_request->length;
    switch (p_request->request)
    {
        case REQ_FW_BEGIN:
            if ((0U != value) || (FW_BEGIN_LEN != length))
            {
                return false;
            }
            uint32_t size = byte_order_load_le32(p_data);
            return (0U != size) && (size <= FLASH_APP_SIZE);

        case REQ_FW_DATA:
            if ((STATE_RECEIVING != p_snapshot->state) || (value != p_snapshot->next_block))
            {
                return false;
            }
            uint32_t remaining = p_snapshot->size - p_snapshot->received;
            uint32_t expected = (remaining < FW_BLOCK_LEN) ? remaining : FW_BLOCK_LEN;
            return (0U != length) && (expected == length);

        case REQ_FW_FINISH:
            return (0U == value) && (0U == length) && (STATE_RECEIVING == p_snapshot->state);

        case REQ_FW_ABORT:
            return (0U == value) && (0U == length);

        case REQ_CFG_WRITE:
            return (0U == value) && (FW_UPDATE_CONFIG_LEN == length);

        case REQ_REBOOT:
            return (value <= 1U) && (0U == length);

        default:
            return false;
    }
}

bool
fw_update_on_control (usb_control_request_t const * p_request,
                      uint8_t * p_data,
                      uint32_t * p_length)
{
    if ((NULL == p_request) || (NULL == p_length) || (0U != p_request->interface_number))
    {
        return false;
    }

    unsigned int gate = atomic_load_explicit(&s_gate, memory_order_acquire);
    if (p_request->device_to_host)
    {
        return reply_in(p_request, p_data, p_length, gate);
    }
    if (((gate & (GATE_BUSY | GATE_DISCONNECT)) != 0U)
        || ((0U != p_request->length) && (NULL == p_data))
        || !valid_out(p_request, p_data, &s_snapshots[gate & GATE_SNAPSHOT]))
    {
        return false;
    }

    s_mailbox.request = p_request->request;
    s_mailbox.value = p_request->value;
    s_mailbox.length = p_request->length;
    if (0U != s_mailbox.length)
    {
        memcpy(s_mailbox.data, p_data, s_mailbox.length);
    }
    (void)atomic_fetch_or_explicit(&s_gate, GATE_BUSY, memory_order_release);
    *p_length = 0U;
    return true;
}

void
fw_update_on_disconnect (void)
{
    (void)atomic_fetch_or_explicit(&s_gate, GATE_DISCONNECT, memory_order_release);
}

/**
 * @brief 推进 FW_FINISH，依次检查长度、Flash CRC 和签名。
 * @param[in,out] p_snapshot 待发布的升级状态和版本。
 * @return FW_FINISH 结果。
 */
static update_error_t
finish_update (update_snapshot_t * p_snapshot)
{
    if (p_snapshot->received != p_snapshot->size)
    {
        return ERROR_LENGTH;
    }

    uint8_t block[FW_BLOCK_LEN];
    crc32_begin();
    for (uint32_t offset = 0U; offset < p_snapshot->size; offset += sizeof(block))
    {
        uint32_t remaining = p_snapshot->size - offset;
        uint32_t length = (remaining < sizeof(block)) ? remaining : sizeof(block);
        if (!flash_read(FLASH_APP_BASE + offset, block, length))
        {
            return ERROR_IMAGE;
        }
        crc32_update(block, length);
    }
    if (s_expected_crc != crc32_end())
    {
        return ERROR_CRC;
    }
    if (!image_verify(&p_snapshot->app_version))
    {
        return ERROR_IMAGE;
    }

    p_snapshot->b_app_valid = true;
    p_snapshot->state = STATE_DONE;
    return ERROR_NONE;
}

/**
 * @brief 编程已通过中断侧验证的一块固件，更新待发布的接收进度。
 * @param[in,out] p_snapshot 待发布的升级状态。
 * @return FW_DATA 结果。
 */
static update_error_t
program_block (update_snapshot_t * p_snapshot)
{
    uint32_t length = s_mailbox.length;
    uint32_t padded = (length + FLASH_PROGRAM_UNIT - 1U) & ~(FLASH_PROGRAM_UNIT - 1U);
    memset(&s_mailbox.data[length], 0xFF, padded - length);
    if (!flash_program(FLASH_APP_BASE + p_snapshot->received, s_mailbox.data, padded))
    {
        return ERROR_PROGRAM;
    }
    p_snapshot->received += length;
    p_snapshot->next_block++;
    return ERROR_NONE;
}

/**
 * @brief 在备用快照中开展本轮改动，当前快照继续供中断读取。
 * @param gate 当前控制字。
 * @return 待发布的快照。
 */
static update_snapshot_t *
stage_snapshot (unsigned int gate)
{
    unsigned int index = gate & GATE_SNAPSHOT;
    update_snapshot_t * p_next = &s_snapshots[index ^ GATE_SNAPSHOT];
    *p_next = s_snapshots[index];
    return p_next;
}

/**
 * @brief 发布操作结果，同时归还 mailbox；保留中断新登记的断开。
 * @param[in,out] p_snapshot 待发布的快照。
 * @param error 最近一次操作结果。
 */
static void
complete_operation (update_snapshot_t * p_snapshot, update_error_t error)
{
    p_snapshot->error = error;
    (void)atomic_fetch_xor_explicit(&s_gate, GATE_SNAPSHOT | GATE_BUSY | GATE_ACTIVE,
                                   memory_order_release);
}

/**
 * @brief 每轮擦除 App 分区的一页，首轮先公布镜像已无效。
 * @param gate 本轮控制字。
 * @param b_first 本轮刚领取 FW_BEGIN 时为 true。
 */
static void
erase_app_step (unsigned int gate, bool b_first)
{
    if (b_first)
    {
        update_snapshot_t * p_next = stage_snapshot(gate);
        p_next->state = STATE_RECEIVING;
        p_next->size = byte_order_load_le32(&s_mailbox.data[0]);
        p_next->received = 0U;
        p_next->next_block = 0U;
        p_next->b_app_valid = false;
        s_expected_crc = byte_order_load_le32(&s_mailbox.data[4]);
        s_erase_address = FLASH_APP_BASE;
        (void)atomic_fetch_xor_explicit(&s_gate, GATE_SNAPSHOT, memory_order_release);
        gate ^= GATE_SNAPSHOT;
    }

    if (!flash_erase_page(s_erase_address))
    {
        update_snapshot_t * p_next = stage_snapshot(gate);
        p_next->state = STATE_FAILED;
        complete_operation(p_next, ERROR_ERASE);
        return;
    }
    s_erase_address += FLASH_PAGE_SIZE;
    if ((FLASH_APP_BASE + FLASH_APP_SIZE) == s_erase_address)
    {
        complete_operation(stage_snapshot(gate), ERROR_NONE);
    }
}

fw_update_reboot_t
fw_update_poll (void)
{
    unsigned int gate = atomic_load_explicit(&s_gate, memory_order_acquire);
    bool b_first = (0U == (gate & GATE_ACTIVE));
    bool b_abort = false;
    if (b_first)
    {
        if (0U == (gate & (GATE_BUSY | GATE_DISCONNECT)))
        {
            return FW_UPDATE_REBOOT_NONE;
        }
        b_abort = (0U != (gate & GATE_DISCONNECT));
        unsigned int claim = (gate & GATE_SNAPSHOT) | GATE_ACTIVE | GATE_BUSY;
        if (!atomic_compare_exchange_strong_explicit(&s_gate, &gate, claim,
                                                     memory_order_acq_rel, memory_order_acquire))
        {
            /* 断开抢在领取前，下一轮优先处理中止。 */
            return FW_UPDATE_REBOOT_NONE;
        }
        gate = claim;
    }

    uint8_t request = b_abort ? REQ_FW_ABORT : s_mailbox.request;
    if (REQ_FW_BEGIN == request)
    {
        erase_app_step(gate, b_first);
        return FW_UPDATE_REBOOT_NONE;
    }

    fw_update_reboot_t reboot = FW_UPDATE_REBOOT_NONE;
    update_error_t error = ERROR_NONE;
    update_snapshot_t * p_next = stage_snapshot(gate);
    switch (request)
    {
        case REQ_FW_DATA:
            error = program_block(p_next);
            break;

        case REQ_FW_FINISH:
            error = finish_update(p_next);
            break;

        case REQ_FW_ABORT:
            p_next->state = STATE_IDLE;
            p_next->received = 0U;
            p_next->size = 0U;
            p_next->next_block = 0U;
            error = ERROR_ABORTED;
            break;

        case REQ_CFG_WRITE:
            if (b_first)
            {
                if (!s_params.config_validate(s_mailbox.data))
                {
                    error = ERROR_CONFIG_CONTENT;
                }
                else if (s_params.config_prepare_write(s_mailbox.data))
                {
                    return FW_UPDATE_REBOOT_NONE;
                }
                else
                {
                    error = ERROR_CONFIG_WRITE;
                }
            }
            else if (s_params.config_commit_write())
            {
                memcpy(p_next->config, s_mailbox.data, sizeof(p_next->config));
                p_next->b_config_valid = true;
            }
            else
            {
                error = ERROR_CONFIG_WRITE;
            }
            break;

        case REQ_REBOOT:
            reboot = (0U == s_mailbox.value) ? FW_UPDATE_REBOOT_NORMAL : FW_UPDATE_REBOOT_STAY;
            break;

        default:
            /* BUSY 只会由已验证的 OUT 请求或断开置位。 */
            break;
    }

    if (((REQ_FW_DATA == request) || (REQ_FW_FINISH == request)) && (ERROR_NONE != error))
    {
        p_next->state = STATE_FAILED;
    }
    complete_operation(p_next, error);
    return reboot;
}

/*** end of file ***/
