//  Copyright 2025. The Tari Project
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

import { Chip, Stack, Tooltip } from "@mui/material";
import { useTimeAgo } from "../../../hooks/useTimeAgo";
import { formatTimestamp } from "../../../utils/helpers";
import { buildTimeChipDisplay } from "./timeChipHelpers";

function TimeChip({ timestamp }: { timestamp: string | null | undefined }) {
  const timeAgo = useTimeAgo(timestamp);
  const display = buildTimeChipDisplay(timeAgo, formatTimestamp(timestamp));

  if (!display) {
    return null;
  }

  return (
    <Tooltip title={display.tooltip} placement="top" arrow>
      <Stack direction="row" spacing={1} alignItems="center">
        <Chip
          label={display.label}
          color="default"
          size="small"
          variant="filled"
          sx={{ padding: "2px 4px 0px 4px", marginTop: "4px" }}
        />
      </Stack>
    </Tooltip>
  );
}

export default TimeChip;
