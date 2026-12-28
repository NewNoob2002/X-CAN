#include "unity.h"

#include <string.h>

#include "usb_descriptors.h"

void setUp(void) { }
void tearDown(void) { }

static uint16_t le16(uint8_t const * p)
{
    return (uint16_t)(p[0] | (p[1] << 8));
}

/* UUID 错一个字节，Windows 就会忽略整个 MS OS 2.0 描述符。 */
void test_bos_has_msos_platform_uuid(void)
{
    /* D8DD60DF-4589-4CC7-9CD2-659D9E648A9F，前三段为小端。 */
    static uint8_t const uuid[16] = {
        0xDFU, 0x60U, 0xDDU, 0xD8U, 0x89U, 0x45U, 0xC7U, 0x4CU,
        0x9CU, 0xD2U, 0x65U, 0x9DU, 0x9EU, 0x64U, 0x8AU, 0x9FU,
    };

    TEST_ASSERT_EQUAL_HEX8_ARRAY(uuid, &g_usb_desc_bos[9], sizeof(uuid));
}

void test_configuration_lengths_add_up(void)
{
    uint32_t offset = 0U;
    uint32_t interfaces = 0U;

    TEST_ASSERT_EQUAL_UINT16(USB_DESC_CONFIG_SIZE, le16(&g_usb_desc_config[2]));
    while (offset < USB_DESC_CONFIG_SIZE)
    {
        TEST_ASSERT_NOT_EQUAL(0U, g_usb_desc_config[offset]);
        interfaces += (g_usb_desc_config[offset + 1U] == 0x04U) ? 1U : 0U;
        offset += g_usb_desc_config[offset];
    }
    TEST_ASSERT_EQUAL_UINT32(USB_DESC_CONFIG_SIZE, offset);
    TEST_ASSERT_EQUAL_UINT32(USB_DESC_INTERFACE_COUNT, interfaces);
}

void test_msos_lengths_add_up_at_every_level(void)
{
    uint8_t const * const p_set = usb_desc_msos();
    uint8_t const * const p_config = &p_set[10];
    uint32_t offset = 18U;
    uint32_t functions = 0U;

    TEST_ASSERT_EQUAL_UINT16(10U, le16(p_set));
    TEST_ASSERT_EQUAL_UINT16(USB_DESC_MSOS_SIZE, le16(&p_set[8]));
    TEST_ASSERT_EQUAL_UINT16(USB_DESC_MSOS_SIZE, le16(&g_usb_desc_bos[29]));
    TEST_ASSERT_EQUAL_UINT16(USB_DESC_MSOS_SIZE - 10U, le16(&p_config[6]));

    while (offset < USB_DESC_MSOS_SIZE)
    {
        uint8_t const * const p_function = &p_set[offset];
        uint8_t const * const p_id = &p_function[8];
        uint8_t const * const p_guid = &p_id[20];

        TEST_ASSERT_EQUAL_UINT16(8U, le16(p_function));
        TEST_ASSERT_EQUAL_UINT8(functions, p_function[4]);
        TEST_ASSERT_EQUAL_STRING("WINUSB", (char const *)&p_id[4]);
        TEST_ASSERT_EQUAL_UINT16(8U + le16(p_id) + le16(p_guid), le16(&p_function[6]));
        TEST_ASSERT_EQUAL_UINT16(10U + le16(&p_guid[6]) + le16(&p_guid[50]), le16(p_guid));
        TEST_ASSERT_EQUAL_UINT8('{', p_guid[52]);
        offset += le16(&p_function[6]);
        ++functions;
    }
    TEST_ASSERT_EQUAL_UINT32(USB_DESC_MSOS_SIZE, offset);
    TEST_ASSERT_EQUAL_UINT32(USB_DESC_INTERFACE_COUNT, functions);
    /* 两个接口的 GUID 必须不同。 */
    TEST_ASSERT_NOT_EQUAL(0, memcmp(&p_set[18 + 28 + 52], &p_set[18 + 160 + 28 + 52], 76));
}

void test_serial_is_uid_in_hex(void)
{
    uint32_t const uid[3] = { 0x01234567U, 0x89ABCDEFU, 0x00F00001U };

    usb_desc_set_serial(uid);

    TEST_ASSERT_EQUAL_STRING("0123456789ABCDEF00F00001", usb_desc_string(3U));
    TEST_ASSERT_NULL(usb_desc_string(6U));
    TEST_ASSERT_NULL(usb_desc_string(0xEEU));
}
