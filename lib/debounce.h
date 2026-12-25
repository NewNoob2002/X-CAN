#ifndef XCAN_DEBOUNCE_H
#define XCAN_DEBOUNCE_H

#include <stdbool.h>
#include <stdint.h>

/**
 * 采样布尔输入通用去抖状态，由调用方分配与持有，内部不依赖任何时间源。
 * 成员仅供实现访问。
 */
typedef struct
{
    uint32_t threshold;
    uint32_t diff_count;
    bool     b_stable;
} debounce_t;

/**
 * @brief 初始化去抖状态。
 *
 * @param[out] p_deb 去抖状态指针。
 * @param b_initial 初始稳定电平。
 * @param threshold 触发状态翻转所需的连续采样次数，必须 >= 1。
 * @return 参数无效时返回 false，且不修改状态。
 */
bool debounce_init (debounce_t * p_deb, bool b_initial, uint32_t threshold);

/**
 * @brief 输入一次原始采样并更新稳定状态。
 *
 * 仅当原始输入连续 threshold 次不同于当前稳定值时翻转；任一次回到稳定值即清零计数。
 *
 * @param[in,out] p_deb 去抖状态指针。
 * @param b_raw 本次采样的原始布尔电平。
 * @return 本次调用导致稳定状态发生变化时返回 true，否则返回 false。
 */
bool debounce_update (debounce_t * p_deb, bool b_raw);

/**
 * @brief 读取当前去抖后的稳定电平。
 *
 * @param p_deb 去抖状态指针；为 NULL 时返回 false。
 * @return 当前稳定布尔电平。
 */
bool debounce_state (debounce_t const * p_deb);

#endif /* XCAN_DEBOUNCE_H */

/*** end of file ***/
