import { queryOptions, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import { apiRequest } from "@/shared/api";
import { type PollIntervalSec, toRefetchInterval, usePollInterval } from "@/shared/polling";
import { queryKeys, shouldRetryQuery } from "@/shared/queryKeys";
import type {
  BootstrapResponse,
  RedeemRequest,
  RedeemResponse,
  WalletOverviewResponse,
} from "@/shared/types";

import {
  mergeRedeemIntoBootstrap,
  mergeRedeemIntoWalletOverview,
} from "./walletModel";

export function fetchWalletOverview(signal?: AbortSignal): Promise<WalletOverviewResponse> {
  return apiRequest<WalletOverviewResponse>("/wallet/overview", { signal });
}

export function redeemVoucherCode(payload: RedeemRequest): Promise<RedeemResponse> {
  return apiRequest<RedeemResponse>("/wallet/redeem", {
    method: "POST",
    body: payload,
  });
}

export function walletOverviewQueryOptions(pollSec: PollIntervalSec) {
  return queryOptions({
    queryKey: queryKeys.walletOverview,
    queryFn: ({ signal }) => fetchWalletOverview(signal),
    refetchInterval: toRefetchInterval(pollSec),
    refetchIntervalInBackground: false,
    refetchOnWindowFocus: false,
    retry: shouldRetryQuery,
  });
}

export function useWalletOverviewQuery() {
  const { pollSec } = usePollInterval();
  return useQuery(walletOverviewQueryOptions(pollSec));
}

export function useRedeemVoucherMutation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (code: string) => redeemVoucherCode({ code }),
    onSuccess: (res) => {
      queryClient.setQueryData<WalletOverviewResponse>(queryKeys.walletOverview, (prev) =>
        mergeRedeemIntoWalletOverview(prev, res),
      );
      queryClient.setQueryData<BootstrapResponse>(queryKeys.bootstrap, (prev) =>
        mergeRedeemIntoBootstrap(prev, res),
      );

      void queryClient.invalidateQueries({ queryKey: queryKeys.walletOverview });
      void queryClient.invalidateQueries({ queryKey: queryKeys.bootstrap });
      void queryClient.invalidateQueries({ queryKey: queryKeys.adminTenants });
    },
  });
}
