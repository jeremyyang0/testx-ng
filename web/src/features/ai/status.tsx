import { useQuery } from '@tanstack/react-query'
import { aiApi } from './api'

export function useAiStatus() {
  const query = useQuery({
    queryKey: ['ai-status'],
    queryFn: aiApi.status,
    staleTime: 60_000,
    retry: false,
  })
  return {
    loading: query.isLoading,
    enabled: query.data?.enabled ?? false,
    reachable: query.data?.reachable ?? false,
  }
}
