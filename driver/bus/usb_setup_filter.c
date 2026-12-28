#include "usb_setup_filter.h"

#include <stddef.h>

#include "usb_if.h"

#define TYPE_MASK           0x60U
#define TYPE_STANDARD       0x00U
#define TYPE_VENDOR         0x40U
#define RECIPIENT_MASK      0x1FU
#define RECIPIENT_DEVICE    0U
#define RECIPIENT_INTERFACE 1U
#define RECIPIENT_ENDPOINT  2U

#define REQ_GET_STATUS      0U
#define REQ_CLEAR_FEATURE   1U
#define REQ_SET_FEATURE     3U
#define REQ_GET_INTERFACE   10U

static bool endpoint_request_allowed(uint8_t request, uint16_t value, uint16_t endpoint,
                                     usb_desc_profile_t const * p_profile)
{
    bool const bulk = p_profile->has_bulk_endpoints
                   && ((endpoint == p_profile->ep_in) || (endpoint == p_profile->ep_out));

    if (request == REQ_GET_STATUS)
    {
        return bulk || (endpoint == 0x00U) || (endpoint == 0x80U);
    }
    /* 只有 ENDPOINT_HALT（值 0），且 EP0 不接受主机置位。 */
    return ((request == REQ_CLEAR_FEATURE) || (request == REQ_SET_FEATURE)) && (value == 0U)
           && bulk;
}

bool usb_setup_allowed_for_profile(uint8_t const p_setup[8],
                                   usb_desc_profile_t const * p_profile)
{
    if ((p_setup == NULL) || (p_profile == NULL))
    {
        return false;
    }

    uint8_t const type = p_setup[0] & TYPE_MASK;
    uint8_t const recipient = p_setup[0] & RECIPIENT_MASK;
    uint8_t const request = p_setup[1];
    uint16_t const value = (uint16_t)(p_setup[2] | ((uint16_t)p_setup[3] << 8));
    uint16_t const index = (uint16_t)(p_setup[4] | ((uint16_t)p_setup[5] << 8));
    uint16_t const length = (uint16_t)(p_setup[6] | ((uint16_t)p_setup[7] << 8));

    /* 上游只在数据阶段前拦截超过其缓冲的 OUT，且只 STALL IN 方向。 */
    if (((p_setup[0] & 0x80U) == 0U) && (length > USB_CONTROL_DATA_MAX))
    {
        return false;
    }
    if (type == TYPE_VENDOR)
    {
        return true; /* 收件人与内容由厂商请求处理函数判定。 */
    }
    if (type != TYPE_STANDARD)
    {
        return false;
    }

    switch (recipient)
    {
        case RECIPIENT_DEVICE:
            return true;

        case RECIPIENT_INTERFACE:
            /*
             * 上游用未检查的 wIndex 写 intf_altsetting[16]；且 SET_INTERFACE(0)
             * 会禁用本接口的批量端点。只有默认备用设置时允许 STALL 该请求。
             */
            return ((request == REQ_GET_STATUS) || (request == REQ_GET_INTERFACE))
                   && (index < p_profile->interface_count);

        case RECIPIENT_ENDPOINT:
            /* 上游用 wIndex 直接索引端点寄存器和状态数组。 */
            return endpoint_request_allowed(request, value, index, p_profile);

        default:
            return false;
    }
}

bool usb_setup_allowed(uint8_t const p_setup[8])
{
    return usb_setup_allowed_for_profile(p_setup, usb_desc_profile());
}
