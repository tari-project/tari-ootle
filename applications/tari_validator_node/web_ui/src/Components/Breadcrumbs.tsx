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

import { Breadcrumbs, Link, Typography } from "@mui/material";
import React from "react";
import { Link as RouterLink } from "react-router-dom";
import useBreadcrumbs from "use-react-router-breadcrumbs";
import { type BreadcrumbRouteConfig, resolveValidatorBreadcrumbItem } from "./breadcrumbsHelpers";

interface BreadcrumbsProps {
  items: BreadcrumbRouteConfig[];
}

const BreadcrumbsComponent: React.FC<BreadcrumbsProps> = ({ items }) => {
  const breadcrumbs = useBreadcrumbs(items);

  const links = breadcrumbs.map(({ match, breadcrumb }: any, index: number) => {
    const item = resolveValidatorBreadcrumbItem(match, breadcrumb?.props?.children, index, breadcrumbs.length);
    if (!item.isLink) {
      return (
        <Typography key={item.key} component="span" color="inherit" sx={{ fontSize: "inherit" }}>
          {item.label}
        </Typography>
      );
    }
    return (
      <Link key={item.key} component={RouterLink} to={item.to} underline="none" color="inherit">
        {item.label}
      </Link>
    );
  });

  return (
    <>
      <Breadcrumbs
        aria-label="breadcrumb"
        separator="›"
        style={{
          fontSize: "0.8rem",
          paddingBottom: "1rem",
        }}
      >
        {links}
      </Breadcrumbs>
    </>
  );
};

export default BreadcrumbsComponent;
