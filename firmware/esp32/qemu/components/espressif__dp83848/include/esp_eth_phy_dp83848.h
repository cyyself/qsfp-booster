#pragma once
#include "esp_eth_phy.h"

#ifdef __cplusplus
extern "C" {
#endif

/** The generic IEEE 802.3 PHY driver, under the DP83848 driver's name (QEMU). */
esp_eth_phy_t *esp_eth_phy_new_dp83848(const eth_phy_config_t *config);

#ifdef __cplusplus
}
#endif
