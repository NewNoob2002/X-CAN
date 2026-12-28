#include "unity.h"

#include <string.h>

#include "usb_descriptors_boot.h"

void setUp(void) { }
void tearDown(void) { }

static uint16_t le16(uint8_t const * p)
{
    return (uint16_t)(p[0] | (p[1] << 8));
}

/* UUID 错一个字节，Windows 就会忽略整个 MS OS 2.0 描述符。 */
void test_boot_bos_has_msos_platform_uuid(void)
{
    /* D8DD60DF-4589-4CC7-9CD2-659D9E648A9F，前三段为小端。 */
    static uint8_t const uuid[16] = {
        0xDFU, 0x60U, 0xDDU, 0xD8U, 0x89U, 0x45U, 0xC7U, 0x4CU,
        0x9CU, 0xD2U, 0x65U, 0x9DU, 0x9EU, 0x64U, 0x8AU, 0x9FU,
    };

    TEST_ASSERT_EQUAL_HEX8_ARRAY(uuid, &g_usb_boot_desc_bos[9], sizeof(uuid));
}

void test_boot_device_and_config_match_contract(void)
{
    usb_desc_profile_t const * const p_profile = usb_desc_profile();

    TEST_ASSERT_EQUAL_PTR(g_usb_boot_desc_device, p_profile->p_device);
    TEST_ASSERT_EQUAL_PTR(g_usb_boot_desc_config, p_profile->p_config);
    TEST_ASSERT_EQUAL_PTR(g_usb_boot_desc_bos, p_profile->p_bos);
    TEST_ASSERT_EQUAL_UINT16(USB_DESC_BOS_SIZE, p_profile->bos_size);
    TEST_ASSERT_EQUAL_PTR(usb_boot_desc_msos(), p_profile->p_msos);
    TEST_ASSERT_EQUAL_UINT16(USB_BOOT_DESC_MSOS_SIZE, p_profile->msos_size);
    TEST_ASSERT_EQUAL_UINT8(1U, p_profile->interface_count);
    TEST_ASSERT_FALSE(p_profile->has_bulk_endpoints);

    /* VID 1209, PID 0002, USB 2.10。 */
    TEST_ASSERT_EQUAL_HEX16(0x0210U, le16(&g_usb_boot_desc_device[2]));
    TEST_ASSERT_EQUAL_HEX16(0x1209U, le16(&g_usb_boot_desc_device[8]));
    TEST_ASSERT_EQUAL_HEX16(0x0002U, le16(&g_usb_boot_desc_device[10]));

    /* 1 个无端点的厂商接口 0。 */
    TEST_ASSERT_EQUAL_UINT16(USB_BOOT_DESC_CONFIG_SIZE, le16(&g_usb_boot_desc_config[2]));
    TEST_ASSERT_EQUAL_UINT8(1U, g_usb_boot_desc_config[4]);
    TEST_ASSERT_EQUAL_UINT8(9U, g_usb_boot_desc_config[9]);
    TEST_ASSERT_EQUAL_UINT8(0x04U, g_usb_boot_desc_config[10]);
    TEST_ASSERT_EQUAL_UINT8(0U, g_usb_boot_desc_config[11]); /* bInterfaceNumber = 0 */
    TEST_ASSERT_EQUAL_UINT8(0U, g_usb_boot_desc_config[13]); /* bNumEndpoints = 0 */
    TEST_ASSERT_EQUAL_HEX8(0xFFU, g_usb_boot_desc_config[14]);
}

void test_boot_msos_is_valid_single_interface_winusb(void)
{
    uint8_t const * const p_set = usb_boot_desc_msos();
    uint8_t const * const p_id = &p_set[10];
    uint8_t const * const p_guid = &p_id[20];

    TEST_ASSERT_EQUAL_UINT16(10U, le16(p_set));
    TEST_ASSERT_EQUAL_UINT16(0x00U, le16(&p_set[2]));
    TEST_ASSERT_EQUAL_UINT16(USB_BOOT_DESC_MSOS_SIZE, le16(&p_set[8]));
    TEST_ASSERT_EQUAL_UINT16(USB_BOOT_DESC_MSOS_SIZE, le16(&g_usb_boot_desc_bos[29]));

    TEST_ASSERT_EQUAL_UINT16(20U, le16(p_id));
    TEST_ASSERT_EQUAL_UINT16(0x03U, le16(&p_id[2]));
    TEST_ASSERT_EQUAL_STRING("WINUSB", (char const *)&p_id[4]);

    TEST_ASSERT_EQUAL_UINT16(132U, le16(p_guid));
    TEST_ASSERT_EQUAL_UINT16(0x04U, le16(&p_guid[2]));
    TEST_ASSERT_EQUAL_UINT16(10U + le16(&p_guid[6]) + le16(&p_guid[50]), le16(p_guid));
    TEST_ASSERT_EQUAL_UINT8('{', p_guid[52]);
}

void test_boot_strings_and_uid_serial(void)
{
    uint32_t const uid[3] = { 0xCAFEBABEU, 0x12345678U, 0x0000ABCDU };

    usb_desc_set_serial(uid);

    TEST_ASSERT_EQUAL_STRING("X-CAN", usb_desc_string(1U));
    TEST_ASSERT_EQUAL_STRING("X-CAN Bootloader", usb_desc_string(2U));
    TEST_ASSERT_EQUAL_STRING("CAFEBABE123456780000ABCD", usb_desc_string(3U));
    TEST_ASSERT_EQUAL_STRING("X-CAN Boot", usb_desc_string(4U));
    TEST_ASSERT_NULL(usb_desc_string(5U));
}
