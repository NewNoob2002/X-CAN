#ifndef BYTE_ORDER_H
#define BYTE_ORDER_H

#include <stdint.h>

/**
 * @brief 从字节缓冲区按小端序读取 uint16_t。
 *
 * 按字节装配，避免未对齐访问；调用方须保证 p_buf 至少指向 2 字节有效内存。
 *
 * @param p_buf 源字节缓冲区指针；为 NULL 时返回 0。
 * @return 解析得到的无符号 16 位整数。
 */
uint16_t byte_order_load_le16 (uint8_t const * p_buf);

/**
 * @brief 从字节缓冲区按小端序读取 uint32_t。
 *
 * 按字节装配，避免未对齐访问；调用方须保证 p_buf 至少指向 4 字节有效内存。
 *
 * @param p_buf 源字节缓冲区指针；为 NULL 时返回 0。
 * @return 解析得到的无符号 32 位整数。
 */
uint32_t byte_order_load_le32 (uint8_t const * p_buf);

/**
 * @brief 将 uint16_t 按小端序写入字节缓冲区。
 *
 * 按字节写入，避免未对齐访问；调用方须保证 p_buf 至少有 2 字节可写空间。
 *
 * @param[out] p_buf 目标字节缓冲区指针；为 NULL 时不执行写入。
 * @param val 待写入的无符号 16 位整数。
 */
void byte_order_store_le16 (uint8_t * p_buf, uint16_t val);

/**
 * @brief 将 uint32_t 按小端序写入字节缓冲区。
 *
 * 按字节写入，避免未对齐访问；调用方须保证 p_buf 至少有 4 字节可写空间。
 *
 * @param[out] p_buf 目标字节缓冲区指针；为 NULL 时不执行写入。
 * @param val 待写入的无符号 32 位整数。
 */
void byte_order_store_le32 (uint8_t * p_buf, uint32_t val);

#endif /* BYTE_ORDER_H */

/*** end of file ***/
