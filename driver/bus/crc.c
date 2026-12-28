/*
 * interface/crc_if.h 的 STM32G4 硬件 CRC 单元实现（RM0440 第 16 章）。
 * 配置为标准 IEEE 802.3 CRC-32（多项式 0x04C11DB7，初值 0xFFFFFFFF，输入按字节反转，
 * 输出整字反转，最终异或 0xFFFFFFFF），与 zlib.crc32 一致。
 */
#include "crc_if.h"

#include <stddef.h>
#include <stdint.h>

#include "stm32g431xx.h"

#define CRC32_POLYNOMIAL 0x04C11DB7U
#define CRC32_INITIAL    0xFFFFFFFFU
#define CRC32_FINAL_XOR  0xFFFFFFFFU

void crc32_begin(void)
{
    /* RM0440 §7.4.14：使能 CRC AHB1 时钟并回读同步。 */
    RCC->AHB1ENR |= RCC_AHB1ENR_CRCEN;
    (void)RCC->AHB1ENR;

    /* RM0440 §16.4.3–§16.4.5：32 位多项式、REV_IN=01（按字节反转）、REV_OUT=1、复位装入 INIT。 */
    CRC->POL = CRC32_POLYNOMIAL;
    CRC->INIT = CRC32_INITIAL;
    CRC->CR = CRC_CR_REV_IN_0 | CRC_CR_REV_OUT | CRC_CR_RESET;
}

void crc32_update(void const * p_data, uint32_t length)
{
    if ((p_data == NULL) || (length == 0U))
    {
        return;
    }

    uint8_t const * p_bytes = (uint8_t const *)p_data;

    /*
     * RM0440 §16.3.3：REV_IN=01 时硬件对 32 位写入的每个字节分别位反转并从高字节
     * 先移入，因此按大端顺序组装 4 字节可保证任意对齐与字节流顺序一致（4 HCLK/字）。
     */
    while (length >= 4U)
    {
        uint32_t const word = ((uint32_t)p_bytes[0] << 24U)
                            | ((uint32_t)p_bytes[1] << 16U)
                            | ((uint32_t)p_bytes[2] << 8U)
                            | (uint32_t)p_bytes[3];
        CRC->DR = word;
        p_bytes += 4U;
        length -= 4U;
    }

    /* RM0440 §16.3.3：尾部 1～3 字节以 8 位右对齐写 CRC_DR（1 HCLK/字节）。 */
    volatile uint8_t * const p_dr8 = (volatile uint8_t *)&CRC->DR;
    while (length > 0U)
    {
        *p_dr8 = *p_bytes;
        ++p_bytes;
        --length;
    }
}

uint32_t crc32_end(void)
{
    return CRC->DR ^ CRC32_FINAL_XOR;
}
