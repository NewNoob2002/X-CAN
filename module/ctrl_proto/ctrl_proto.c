#include "ctrl_proto.h"

#include "byte_order.h"

#include <stddef.h>
#include <string.h>

_Static_assert(CTRL_PROTO_INFO_LEN <= USB_CONTROL_DATA_MAX,
               "GET_INFO payload exceeds USB control buffer limit");
_Static_assert(CTRL_PROTO_STATUS_LEN <= USB_CONTROL_DATA_MAX,
               "GET_STATUS payload exceeds USB control buffer limit");
_Static_assert(CTRL_PROTO_CAN_DIAG_LEN <= USB_CONTROL_DATA_MAX,
               "GET_CAN_DIAG payload exceeds USB control buffer limit");

/**
 * @brief 将完整应答按 wLength 截断后写入控制传输缓冲。
 *
 * @param p_payload 已编码的完整载荷。
 * @param payload_len 完整载荷长度。
 * @param w_length 主机请求的 wLength。
 * @param[out] p_data USB 应答缓冲。
 * @param[out] p_length 实际输出字节数。
 * @return 参数有效返回 true，否则返回 false。
 */
static bool
write_in_response (uint8_t const * p_payload,
                   uint32_t payload_len,
                   uint16_t w_length,
                   uint8_t * p_data,
                   uint32_t * p_length)
{
    uint32_t req_len = (uint32_t)w_length;
    uint32_t out_len = (req_len < payload_len) ? req_len : payload_len;

    if (out_len > USB_CONTROL_DATA_MAX)
    {
        out_len = USB_CONTROL_DATA_MAX;
    }

    if (out_len > 0U)
    {
        if (NULL == p_data)
        {
            return false;
        }

        memcpy(p_data, p_payload, (size_t)out_len);
    }

    *p_length = out_len;
    return true;
}

bool
ctrl_proto_on_control (usb_control_request_t const * p_request,
                       uint8_t * p_data,
                       uint32_t * p_length,
                       ctrl_proto_info_t const * p_info,
                       ctrl_proto_status_t const * p_status,
                       ctrl_proto_can_diag_t const * p_can_diag)
{
    if ((NULL == p_request) || (NULL == p_length))
    {
        return false;
    }

    if (((uint8_t)USB_INTERFACE_CONTROL != p_request->interface_number)
        || (0U != p_request->value))
    {
        return false;
    }

    switch (p_request->request)
    {
        case CTRL_PROTO_REQ_GET_INFO:
        {
            if (!p_request->device_to_host || (NULL == p_info))
            {
                return false;
            }

            uint8_t payload[CTRL_PROTO_INFO_LEN];
            /* 按本版本支持掩码过滤能力位，避免未实现功能被误报。 */
            uint32_t caps = p_info->capabilities & CTRL_PROTO_CAP_SUPPORTED_MASK;

            byte_order_store_le16(&payload[0], CTRL_PROTO_VERSION);
            byte_order_store_le16(&payload[2], 0U);
            payload[4] = p_info->fw_major;
            payload[5] = p_info->fw_minor;
            payload[6] = p_info->fw_patch;
            payload[7] = p_info->hw_revision;
            byte_order_store_le32(&payload[8], caps);
            memcpy(&payload[12], p_info->device_id, CTRL_PROTO_DEVICE_ID_LEN);

            return write_in_response(payload,
                                     CTRL_PROTO_INFO_LEN,
                                     p_request->length,
                                     p_data,
                                     p_length);
        }

        case CTRL_PROTO_REQ_GET_STATUS:
        {
            if (!p_request->device_to_host || (NULL == p_status))
            {
                return false;
            }

            uint8_t payload[CTRL_PROTO_STATUS_LEN];

            byte_order_store_le32(&payload[0], p_status->uptime_ms);
            payload[4] = p_status->b_termination_on ? 1U : 0U;
            payload[5] = p_status->b_clock_fault ? 1U : 0U;
            payload[6] = p_status->can_state;
            payload[7] = 0U; /* reserved0 */
            byte_order_store_le32(&payload[8], p_status->can_rx_dropped);
            byte_order_store_le32(&payload[12], p_status->usb_rx_rejected);
            byte_order_store_le32(&payload[16], p_status->log_dropped);

            return write_in_response(payload,
                                     CTRL_PROTO_STATUS_LEN,
                                     p_request->length,
                                     p_data,
                                     p_length);
        }

        case CTRL_PROTO_REQ_GET_CAN_DIAG:
        {
            if (!p_request->device_to_host || (NULL == p_can_diag))
            {
                return false;
            }

            uint8_t payload[CTRL_PROTO_CAN_DIAG_LEN];

            payload[0] = p_can_diag->can_state;
            payload[1] = 0U; /* reserved0 */
            byte_order_store_le16(&payload[2], p_can_diag->bus_load_permille);
            byte_order_store_le32(&payload[4], p_can_diag->tx_errors);
            byte_order_store_le32(&payload[8], p_can_diag->rx_errors);
            byte_order_store_le32(&payload[12], p_can_diag->rx_dropped);
            byte_order_store_le32(&payload[16], p_can_diag->tx_failed);
            byte_order_store_le32(&payload[20], p_can_diag->bus_off_count);
            byte_order_store_le32(&payload[24], p_can_diag->err_stuff);
            byte_order_store_le32(&payload[28], p_can_diag->err_form);
            byte_order_store_le32(&payload[32], p_can_diag->err_ack);
            byte_order_store_le32(&payload[36], p_can_diag->err_bit_recessive);
            byte_order_store_le32(&payload[40], p_can_diag->err_bit_dominant);
            byte_order_store_le32(&payload[44], p_can_diag->err_crc);
            byte_order_store_le32(&payload[48], p_can_diag->rx_frames);
            byte_order_store_le32(&payload[52], p_can_diag->tx_frames);
            byte_order_store_le32(&payload[56], p_can_diag->rx_fps);
            byte_order_store_le32(&payload[60], p_can_diag->tx_fps);

            return write_in_response(payload,
                                     CTRL_PROTO_CAN_DIAG_LEN,
                                     p_request->length,
                                     p_data,
                                     p_length);
        }

        case CTRL_PROTO_REQ_ENTER_BOOT:
        {
            if (p_request->device_to_host || (0U != p_request->length))
            {
                return false;
            }

            *p_length = 0U;
            return true;
        }

        default:
            /* 注入请求由集成层先交给 inject_policy，其他未知编号 STALL。 */
            return false;
    }
}

/*** end of file ***/
