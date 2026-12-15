-- Store encrypted AO3 login credentials per Luthesca account so users can
-- refresh their AO3 session token ("Get new token") from /ao3/session.
ALTER TABLE ao3_sessions ADD COLUMN ao3_login TEXT;
ALTER TABLE ao3_sessions ADD COLUMN password_enc TEXT;
