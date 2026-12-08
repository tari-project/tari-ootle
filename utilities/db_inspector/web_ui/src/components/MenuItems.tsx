//  Copyright 2022. The Tari Project
//
//  Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
//  following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
//  disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
//  following disclaimer in the documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
//  products derived from this software without specific prior written permission.
//
//  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
//  INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
//  DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//  SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
//  SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
//  WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
//  USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

import { OilBarrel } from "@mui/icons-material";
import Box from "@mui/material/Box";
import Fade from "@mui/material/Fade";
import ListItemButton from "@mui/material/ListItemButton";
import ListItemIcon from "@mui/material/ListItemIcon";
import ListItemText from "@mui/material/ListItemText";
import { useTheme } from "@mui/material/styles";
import Tooltip from "@mui/material/Tooltip";
import { GiOilDrum } from "react-icons/gi";
import { IoHome, IoHomeOutline } from "react-icons/io5";
import { TiSpanner, TiSpannerOutline } from "react-icons/ti";
import { NavLink } from "react-router-dom";
import { useDatabasesList } from "../store/databases.ts";
import { buildSidebarNavItems, type SidebarNavItem } from "./menuItemsHelpers";
import ThemeSwitcher from "./ThemeSwitcher";

function MainListItems() {
  const theme = useTheme();

  const { data: databases, isLoading, error, status } = useDatabasesList();

  const iconStyle = {
    height: 22,
    width: 22,
  };

  const activeIconStyle = {
    height: 22,
    width: 22,
    color: theme.palette.primary.main,
  };

  const iconsForKind = (kind: SidebarNavItem["iconKind"]) => {
    switch (kind) {
      case "home":
        return {
          icon: <IoHomeOutline style={iconStyle} />,
          activeIcon: <IoHome style={activeIconStyle} />,
        };
      case "test":
        return {
          icon: <TiSpannerOutline style={iconStyle} />,
          activeIcon: <TiSpanner style={activeIconStyle} />,
        };
      case "database":
        return {
          icon: <GiOilDrum style={iconStyle} />,
          activeIcon: <OilBarrel style={activeIconStyle} />,
        };
    }
  };

  const mainItems = buildSidebarNavItems(databases);

  return (
    <Box
      style={{
        display: "flex",
        flexDirection: "column",
        justifyContent: "space-between",
        height: "calc(100vh - 84px)",
      }}
    >
      <Box>
        {mainItems.map(({ key, title, link, end, iconKind }) => {
          const { icon, activeIcon } = iconsForKind(iconKind);
          return (
            <NavLink
              key={key}
              to={link}
              end={end}
              style={{
                textDecoration: "none",
                color: "inherit",
              }}
            >
              {({ isActive }) => (
                <ListItemButton
                  sx={{
                    paddingLeft: "22px",
                    paddingRight: "22px",
                  }}
                >
                  <Tooltip
                    slots={{ transition: Fade }}
                    slotProps={{ transition: { timeout: 300 } }}
                    title={title}
                    followCursor={false}
                    placement="right"
                    arrow
                  >
                    <ListItemIcon>{isActive ? activeIcon : icon}</ListItemIcon>
                  </Tooltip>
                  <ListItemText secondary={title} />
                </ListItemButton>
              )}
            </NavLink>
          );
        })}
        {status === "error" && (
          <Box sx={{ px: 2, py: 1 }}>
            <p>Error loading databases: {error.message}</p>
          </Box>
        )}
        {isLoading && (
          <Box sx={{ px: 2, py: 1 }}>
            <p>Loading...</p>
          </Box>
        )}
      </Box>
      <ThemeSwitcher />
    </Box>
  );
}

export default MainListItems;
