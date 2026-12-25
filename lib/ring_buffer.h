#ifndef XCAN_RING_BUFFER_H
#define XCAN_RING_BUFFER_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>

/**
 * 单生产者、单消费者字节环形缓冲，两端可分别位于任务和中断。
 * 索引自由递增并自然回绕，因此全部容量均可使用。成员仅供实现访问。
 */
typedef struct
{
    uint8_t * p_storage;
    uint32_t capacity;
    _Atomic uint32_t head; /* 仅生产者写入 */
    _Atomic uint32_t tail; /* 仅消费者写入 */
} ring_buffer_t;

/**
 * @brief 绑定存储区并清空。调用期间两端均不得访问。
 * @param capacity 字节数，必须为 2 的非零次幂。
 * @return 参数无效时返回 false，且不修改缓冲。
 */
bool ring_buffer_init(ring_buffer_t * p_ring, uint8_t * p_storage, uint32_t capacity);

/**
 * @brief 整段写入，仅生产者调用。空间不足时不写入任何字节。
 * @return 全部写入时返回 true，长度为 0 时也返回 true。
 */
bool ring_buffer_write(ring_buffer_t * p_ring, uint8_t const * p_data, uint32_t length);

/**
 * @brief 取出一个字节，仅消费者调用。
 * @return 缓冲为空时返回 false，且不修改 p_byte。
 */
bool ring_buffer_read_byte(ring_buffer_t * p_ring, uint8_t * p_byte);

#endif
