#ifndef XCAN_MCUBOOT_LOGGING_H
#define XCAN_MCUBOOT_LOGGING_H

/* Boot 不输出 MCUboot 日志，校验结果由升级协议上报。 */
#define MCUBOOT_LOG_MODULE_DECLARE(domain)
#define MCUBOOT_LOG_MODULE_REGISTER(domain)
#define MCUBOOT_LOG_ERR(...) ((void)0)
#define MCUBOOT_LOG_WRN(...) ((void)0)
#define MCUBOOT_LOG_INF(...) ((void)0)
#define MCUBOOT_LOG_DBG(...) ((void)0)
#define MCUBOOT_LOG_SIM(...) ((void)0)

#endif
