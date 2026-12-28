#ifndef XCAN_CRC_IF_H
#define XCAN_CRC_IF_H

#include <stdint.h>

/**
 * 标准 CRC-32（与 zlib.crc32 相同）："123456789" 的结果为 0xCBF43926。
 * 只有一个计算上下文，仅由 Boot 主循环调用，不可重入。
 */
void crc32_begin(void);
void crc32_update(void const * p_data, uint32_t length);
/** @brief 返回已输入数据的 CRC。之后须重新调用 crc32_begin()。 */
uint32_t crc32_end(void);

#endif
