#include "ring_buffer.h"

#include <stddef.h>
#include <string.h>

_Static_assert(sizeof(size_t) >= sizeof(uint32_t),
               "size_t must hold uint32_t ring buffer lengths");

/**
 * @brief 检查环形缓冲控制块是否已有效初始化。
 *
 * @param p_ring 环形缓冲指针。
 * @return 非空且已绑定非零容量存储区时返回 true。
 */
static bool
is_ring_valid (ring_buffer_t const * p_ring)
{
    return (NULL != p_ring)
           && (NULL != p_ring->p_storage)
           && (0U != p_ring->capacity);
}

/**
 * @brief 将数据按存储区回绕边界拆分为至多两段写入。
 *
 * 调用方已保证 capacity 为 2 的非零次幂且 length 不超过剩余空间。
 *
 * @param p_storage 环形缓冲存储区首地址。
 * @param capacity 存储区容量（字节）。
 * @param head 写入起始处的自由递增写索引。
 * @param p_data 源数据指针。
 * @param length 待写入字节数，非零。
 */
static void
copy_segments (uint8_t * p_storage,
               uint32_t capacity,
               uint32_t head,
               uint8_t const * p_data,
               uint32_t length)
{
    /* capacity 为 2 的幂，按位与等价于取模且索引 2^32 回绕前后结果一致。 */
    uint32_t start       = head & (capacity - 1U);
    uint32_t first_chunk = capacity - start;

    if (length <= first_chunk)
    {
        /* 静态断言已保证 size_t 宽度不少于 uint32_t，转换无截断。 */
        memcpy(&p_storage[start], p_data, (size_t)length);
    }
    else
    {
        uint32_t second_chunk = length - first_chunk;

        /* 静态断言已保证 size_t 宽度不少于 uint32_t，转换无截断。 */
        memcpy(&p_storage[start], p_data, (size_t)first_chunk);
        memcpy(&p_storage[0], &p_data[first_chunk], (size_t)second_chunk);
    }
}

bool
ring_buffer_init (ring_buffer_t * p_ring,
                  uint8_t * p_storage,
                  uint32_t capacity)
{
    bool b_ok = false;

    if ((NULL != p_ring)
        && (NULL != p_storage)
        && (0U != capacity)
        && (0U == (capacity & (capacity - 1U))))
    {
        p_ring->p_storage = p_storage;
        p_ring->capacity  = capacity;
        atomic_init(&p_ring->head, 0U);
        atomic_init(&p_ring->tail, 0U);
        b_ok = true;
    }

    return b_ok;
}

bool
ring_buffer_write (ring_buffer_t * p_ring,
                   uint8_t const * p_data,
                   uint32_t length)
{
    bool b_written = false;

    if (is_ring_valid(p_ring) && (0U == length))
    {
        /* 长度为 0 时不触碰 p_data，避免 memcpy(dst, NULL, 0) 的未定义行为。 */
        b_written = true;
    }
    else if (is_ring_valid(p_ring) && (NULL != p_data))
    {
        /* 仅生产者写 head，用 relaxed；acquire 读取 tail 确保覆盖前消费完成。 */
        uint32_t head       = atomic_load_explicit(&p_ring->head,
                                                   memory_order_relaxed);
        uint32_t tail       = atomic_load_explicit(&p_ring->tail,
                                                   memory_order_acquire);
        uint32_t capacity   = p_ring->capacity;
        /* 无符号差值在 2^32 回绕时仍准确；用剩余空间比较避免 used+length 溢出。 */
        uint32_t used       = head - tail;
        uint32_t free_space = capacity - used;

        if (length <= free_space)
        {
            copy_segments(p_ring->p_storage, capacity, head, p_data, length);
            /* release 发布新 head，确保写入的字节对消费者可见。 */
            atomic_store_explicit(&p_ring->head,
                                  head + length,
                                  memory_order_release);
            b_written = true;
        }
    }
    else
    {
        /* 无效缓冲或非零长度空指针输入，拒绝写入。 */
    }

    return b_written;
}

bool
ring_buffer_read_byte (ring_buffer_t * p_ring, uint8_t * p_byte)
{
    bool b_read = false;

    if (is_ring_valid(p_ring) && (NULL != p_byte))
    {
        /* 仅消费者写 tail，用 relaxed；acquire 读取 head 确保读到已发布字节。 */
        uint32_t tail = atomic_load_explicit(&p_ring->tail,
                                             memory_order_relaxed);
        uint32_t head = atomic_load_explicit(&p_ring->head,
                                             memory_order_acquire);

        if (head != tail)
        {
            uint32_t idx = tail & (p_ring->capacity - 1U);

            *p_byte = p_ring->p_storage[idx];
            /* release 发布新 tail，确保读完槽位后生产者才可复用。 */
            atomic_store_explicit(&p_ring->tail,
                                  tail + 1U,
                                  memory_order_release);
            b_read = true;
        }
    }

    return b_read;
}

/*** end of file ***/
