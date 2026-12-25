#include "osal_if.h"

/**
 * @brief 周期性让出 CPU，使空闲任务也可被调度。
 * @param p_argument 任务参数，本任务不使用。
 */
static void system_task(void * p_argument)
{
    (void)p_argument;
    for (;;)
    {
        osal_delay_ticks(1U);
    }
}

int main(void)
{
    osal_start(system_task);
}
