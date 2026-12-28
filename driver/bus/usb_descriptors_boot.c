#include "usb_descriptors_boot.h"

#include <stddef.h>

#define LE16(value) (uint8_t)((value) & 0xFFU), (uint8_t)((value) >> 8)
#define LE32(value) LE16((value) & 0xFFFFU), LE16((value) >> 16)

#define WINDOWS_8_1 0x06030000UL

/* Boot 字符串索引。 */
#define STR_MANUFACTURER 1U
#define STR_PRODUCT      2U
#define STR_SERIAL       3U
#define STR_BOOT         4U

uint8_t const g_usb_boot_desc_device[USB_DESC_DEVICE_SIZE] = {
    18U, 0x01U, LE16(0x0210U), 0U, 0U, 0U, 64U,
    LE16(USB_BOOT_DESC_VID), LE16(USB_BOOT_DESC_PID), /* 仅限内部测试，见头文件警告。 */
    LE16(0x0100U), STR_MANUFACTURER, STR_PRODUCT, STR_SERIAL, 1U,
};

uint8_t const g_usb_boot_desc_config[USB_BOOT_DESC_CONFIG_SIZE] = {
    /* 仅接口 0（厂商类、无批量端点），总线供电，保守声明 500 mA。 */
    9U, 0x02U, LE16(USB_BOOT_DESC_CONFIG_SIZE), USB_BOOT_DESC_INTERFACE_COUNT, 1U, 0U, 0x80U, 250U,

    9U, 0x04U, 0U, 0U, 0U, 0xFFU, 0xFFU, 0xFFU, STR_BOOT,
};

uint8_t const g_usb_boot_desc_bos[USB_DESC_BOS_SIZE] = {
    5U, 0x0FU, LE16(USB_DESC_BOS_SIZE), 1U,
    /* 平台能力：MS OS 2.0，UUID D8DD60DF-4589-4CC7-9CD2-659D9E648A8A。 */
    28U, 0x10U, 0x05U, 0U,
    0xDFU, 0x60U, 0xDDU, 0xD8U, 0x89U, 0x45U, 0xC7U, 0x4CU,
    0x9CU, 0xD2U, 0x65U, 0x9DU, 0x9EU, 0x64U, 0x8AU, 0x8AU,
    LE32(WINDOWS_8_1), LE16(USB_BOOT_DESC_MSOS_SIZE), USB_DESC_MSOS_VENDOR_CODE, 0U,
};

_Static_assert(sizeof(g_usb_boot_desc_config) == USB_BOOT_DESC_CONFIG_SIZE,
               "Boot configuration wTotalLength");
_Static_assert(sizeof(g_usb_boot_desc_bos) == USB_DESC_BOS_SIZE, "Boot BOS wTotalLength");

/*
 * 单接口非复合设备的 MS OS 2.0 描述符集：按规范直接由 Set Header 接
 * Compatible ID（WINUSB）与 Registry Property（DeviceInterfaceGUIDs），
 * 不带复合设备专用的 Configuration/Function Subset Header。
 */
typedef struct __attribute__((packed))
{
    uint16_t length;
    uint16_t type;
    uint16_t data_type;
    uint16_t name_length;
    uint16_t name[21];
    uint16_t data_length;
    uint16_t data[40]; /* REG_MULTI_SZ：GUID 之后需要两个 NUL。 */
} boot_msos_guid_t;

typedef struct __attribute__((packed))
{
    uint16_t         length;
    uint16_t         type;
    uint32_t         windows_version;
    uint16_t         total_length;
    uint16_t         id_length;
    uint16_t         id_type;
    char             compatible_id[8];
    char             sub_compatible_id[8];
    boot_msos_guid_t guid;
} boot_msos_set_t;

_Static_assert(sizeof(boot_msos_guid_t) == 132U, "Boot MS OS 2.0 registry property length");
_Static_assert(sizeof(boot_msos_set_t) == USB_BOOT_DESC_MSOS_SIZE,
               "Boot MS OS 2.0 set wTotalLength");

static boot_msos_set_t const s_boot_msos = {
    .length = 10U,
    .type = 0x00U,
    .windows_version = WINDOWS_8_1,
    .total_length = sizeof(boot_msos_set_t),
    .id_length = 20U,
    .id_type = 0x03U,
    .compatible_id = "WINUSB",
    .guid = {
        .length = sizeof(boot_msos_guid_t),
        .type = 0x04U,
        .data_type = 7U,
        .name_length = 42U,
        .name = u"DeviceInterfaceGUIDs",
        .data_length = 80U,
        .data = u"{7F9B2C41-3E8A-4D56-9A12-6C0E4B8D2F10}",
    },
};

static char s_serial[USB_DESC_SERIAL_CHARS + 1U];

uint8_t const * usb_boot_desc_msos(void)
{
    return (uint8_t const *)&s_boot_msos;
}

usb_desc_profile_t const * usb_desc_profile(void)
{
    static usb_desc_profile_t const profile = {
        .p_device = g_usb_boot_desc_device,
        .p_config = g_usb_boot_desc_config,
        .p_bos = g_usb_boot_desc_bos,
        .bos_size = USB_DESC_BOS_SIZE,
        .p_msos = (uint8_t const *)&s_boot_msos,
        .msos_size = USB_BOOT_DESC_MSOS_SIZE,
        .interface_count = USB_BOOT_DESC_INTERFACE_COUNT,
        .has_bulk_endpoints = false,
        .ep_in = 0U,
        .ep_out = 0U,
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
        "X-CAN Bootloader",
        s_serial,
        "X-CAN Boot",
    };

    return (index < (sizeof(strings) / sizeof(strings[0]))) ? strings[index] : NULL;
}
