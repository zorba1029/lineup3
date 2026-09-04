import { useEffect, useState, type ReactNode } from 'react';
import { Navigate, useLocation } from 'react-router-dom';
import { refreshAccessToken } from '@/lib/api';
import { useAuthStore } from '@/lib/auth';
import { useMe } from '@/features/auth/useMe';

/**
 * 보호 라우트 가드.
 * access 토큰은 메모리에만 있으므로 새로고침 직후엔 항상 없다 —
 * httpOnly 쿠키로 silent refresh를 1회 시도한 뒤에 로그인 리다이렉트를 판단한다.
 */
export function RequireAuth({ children }: { children: ReactNode }) {
  const accessToken = useAuthStore((s) => s.accessToken);
  const location = useLocation();
  const [restoring, setRestoring] = useState(!accessToken);

  useEffect(() => {
    if (accessToken) return;
    let alive = true;
    refreshAccessToken().finally(() => {
      if (alive) setRestoring(false);
    });
    return () => {
      alive = false;
    };
  }, [accessToken]);

  useMe();

  if (!accessToken && restoring) {
    return (
      <div className="flex min-h-dvh items-center justify-center text-sub">
        불러오는 중…
      </div>
    );
  }
  if (!accessToken) {
    return <Navigate to="/login" replace state={{ from: location }} />;
  }
  return <>{children}</>;
}
