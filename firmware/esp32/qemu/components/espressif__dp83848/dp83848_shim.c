#include "esp_eth_phy_dp83848.h"

esp_eth_phy_t *esp_eth_phy_new_dp83848(const eth_phy_config_t *config)
{
    return esp_eth_phy_new_generic(config);
}
