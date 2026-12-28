#include "usb_descriptors.h"

#include <stddef.h>

#include "usb_if.h"

#define LE16(value) (uint8_t)((value) & 0xFFU), (uint8_t)((value) >> 8)
#define LE32(value) LE16((value) & 0xFFFFU), LE16((value) >> 16)

#define WINDOWS_8_1 0x06030000UL

/* 字符串索引。 */
#define STR_MANUFACTURER 1U
#define STR_PRODUCT      2U
#define STR_SERIAL       3U
#define STR_CAN          4U
#define STR_CONTROL      5U

_Static_assert(USB_INTERFACE_CAN == 0 && USB_INTERFACE_CONTROL == 1, "interface numbering");

uint8_t const g_usb_desc_device[USB_DESC_DEVICE_SIZE] = {
    18U, 0x01U, LE16(0x0210U), 0U, 0U, 0U, 64U,
    LE16(USB_DESC_VID), LE16(USB_DESC_PID), /* 仅限内部测试，见头文件警告。 */
    LE16(0x0100U), STR_MANUFACTURER, STR_PRODUCT, STR_SERIAL, 1U,
};

uint8_t const g_usb_desc_config[] = {
    /*
     * 原理图：仅由 VBUS 供电（自恢复保险丝后接 LDO），故为总线供电。
     * 整机电流尚未实测，保守声明 500 mA。
     */
    9U, 0x02U, LE16(USB_DESC_CONFIG_SIZE), USB_DESC_INTERFACE_COUNT, 1U, 0U, 0x80U, 250U,

    9U, 0x04U, USB_INTERFACE_CAN, 0U, 2U, 0xFFU, 0xFFU, 0xFFU, STR_CAN,
    7U, 0x05U, USB_DESC_EP_IN, 0x02U, LE16(USB_DESC_BULK_MPS), 0U,
    7U, 0x05U, USB_DESC_EP_OUT, 0x02U, LE16(USB_DESC_BULK_MPS), 0U,

    9U, 0x04U, USB_INTERFACE_CONTROL, 0U, 0U, 0xFFU, 0xFFU, 0xFFU, STR_CONTROL,
};

uint8_t const g_usb_desc_bos[] = {
    5U, 0x0FU, LE16(USB_DESC_BOS_SIZE), 1U,
    /* 平台能力：MS OS 2.0，UUID D8DD60DF-4589-4CC7-9CD2-659D9E648A9F。 */
    28U, 0x10U, 0x05U, 0U,
    0xDFU, 0x60U, 0xDDU, 0xD8U, 0x89U, 0x45U, 0xC7U, 0x4CU,
    0x9CU, 0xD2U, 0x65U, 0x9DU, 0x9EU, 0x64U, 0x8AU, 0x9FU,
    LE32(WINDOWS_8_1), LE16(USB_DESC_MSOS_SIZE), USB_DESC_MSOS_VENDOR_CODE, 0U,
};

_Static_assert(sizeof(g_usb_desc_config) == USB_DESC_CONFIG_SIZE, "configuration wTotalLength");
_Static_assert(sizeof(g_usb_desc_bos) == USB_DESC_BOS_SIZE, "BOS wTotalLength");

/* MS OS 2.0 描述符集。全部成员按 1 字节对齐，目标与主机均为小端。 */
typedef struct __attribute__((packed))
{
    uint16_t length;
    uint16_t type;
    uint16_t data_type;
    uint16_t name_length;
    uint16_t name[21];
    uint16_t data_length;
    uint16_t data[40]; /* REG_MULTI_SZ：GUID 之后需要两个 NUL。 */
} msos_guid_t;

typedef struct __attribute__((packed))
{
    uint16_t length;
    uint16_t type;
    uint8_t first_interface;
    uint8_t reserved;
    uint16_t subset_length;
    uint16_t id_length;
    uint16_t id_type;
    char compatible_id[8];
    char sub_compatible_id[8];
    msos_guid_t guid;
} msos_function_t;

typedef struct __attribute__((packed))
{
    uint16_t length;
    uint16_t type;
    uint32_t windows_version;
    uint16_t total_length;
    uint16_t config_length;
    uint16_t config_type;
    uint8_t config_value; /* Windows 按配置索引解释，单配置时必须为 0。 */
    uint8_t config_reserved;
    uint16_t config_total_length;
    msos_function_t function[USB_DESC_INTERFACE_COUNT];
} msos_set_t;

_Static_assert(sizeof(msos_guid_t) == 132U, "MS OS 2.0 registry property length");
_Static_assert(sizeof(msos_function_t) == 160U, "MS OS 2.0 function subset length");
_Static_assert(sizeof(msos_set_t) == USB_DESC_MSOS_SIZE, "MS OS 2.0 set wTotalLength");

#define MSOS_FUNCTION(interface, guid_string)                                  \
    {                                                                          \
        .length = 8U, .type = 0x02U, .first_interface = (interface),           \
        .subset_length = sizeof(msos_function_t), .id_length = 20U,            \
        .id_type = 0x03U, .compatible_id = "WINUSB",                           \
        .guid = {                                                              \
            .length = sizeof(msos_guid_t), .type = 0x04U, .data_type = 7U,     \
            .name_length = 42U, .name = u"DeviceInterfaceGUIDs",               \
            .data_length = 80U, .data = guid_string,                           \
        },                                                                     \
    }

static msos_set_t const s_msos = {
    .length = 10U,
    .type = 0x00U,
    .windows_version = WINDOWS_8_1,
    .total_length = sizeof(msos_set_t),
    .config_length = 8U,
    .config_type = 0x01U,
    .config_value = 0U,
    .config_total_length = sizeof(msos_set_t) - 10U,
    .function = {
        MSOS_FUNCTION(USB_INTERFACE_CAN, u"{DBD834BA-74D2-42C2-8AF7-D135EA143C60}"),
        MSOS_FUNCTION(USB_INTERFACE_CONTROL, u"{F3D4B4EB-2896-4DA0-8E65-DEE71DE1EBEF}"),
    },
};

static char s_serial[USB_DESC_SERIAL_CHARS + 1U];

uint8_t const * usb_desc_msos(void)
{
    return (uint8_t const *)&s_msos;
}

usb_desc_profile_t const * usb_desc_profile(void)
{
    static usb_desc_profile_t const profile = {
        .p_device = g_usb_desc_device,
        .p_config = g_usb_desc_config,
        .p_bos = g_usb_desc_bos,
        .bos_size = USB_DESC_BOS_SIZE,
        .p_msos = (uint8_t const *)&s_msos,
        .msos_size = USB_DESC_MSOS_SIZE,
        .interface_count = USB_DESC_INTERFACE_COUNT,
        .has_bulk_endpoints = true,
        .ep_in = USB_DESC_EP_IN,
        .ep_out = USB_DESC_EP_OUT,
    };

    return &profile;
}

void usb_desc_set_serial(uint32_t const uid[3])
{
    static char const digits[] = "0123456789ABCDEF";

    for (uint32_t index = 0U; index < USB_DESC_SERIAL_CHARS; ++index)
    {
        uint32_t const shift = 28U - ((index % 8U) * 4U);
        s_serial[index] = digits[(uid[index / 8U] >> shift) & 0xFU];
    }
    s_serial[USB_DESC_SERIAL_CHARS] = '\0';
}

char const * usb_desc_string(uint8_t index)
{
    static char const * const strings[] = {
        "\x09\x04", /* 英语（美国） */
        "X-CAN",
        "X-CAN Analyzer",
        s_serial,
        "X-CAN CAN",
        "X-CAN Control",
    };

    return (index < (sizeof(strings) / sizeof(strings[0]))) ? strings[index] : NULL;
}
