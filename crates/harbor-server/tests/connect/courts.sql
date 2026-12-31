CREATE TABLE venue (code VARCHAR(8) PRIMARY KEY, label VARCHAR(80) NOT NULL);
CREATE TABLE player (ref INT PRIMARY KEY, given VARCHAR(80) NOT NULL, family VARCHAR(80) NOT NULL, dob DATETIME NULL, email VARCHAR(200) NULL, edited DATETIME NOT NULL);
CREATE TABLE deal (ref INT PRIMARY KEY, player INT NOT NULL, venue VARCHAR(8) NOT NULL, kind ENUM('gold', 'junior') NOT NULL, stopped BIT(1) NOT NULL DEFAULT 0,
  opened DATETIME NOT NULL, closed DATETIME NULL, fee DECIMAL(10,2) NOT NULL, edited DATETIME NOT NULL);
CREATE TABLE remark (ref INT PRIMARY KEY, player INT NOT NULL, words TEXT NOT NULL, said_at DATETIME NOT NULL);
INSERT INTO venue VALUES ('N', 'Tidewater Courts North'), ('S', 'Tidewater Courts South');
-- 23:00 the evening before is midnight in Lisbon in summer, on this server's clock
INSERT INTO player
  WITH RECURSIVE n (seq) AS (SELECT 1 UNION ALL SELECT seq + 1 FROM n WHERE seq < 90)
  SELECT seq, CONCAT('Zoë ', seq), 'O''Moss', DATE_ADD('1980-06-01 23:00:00', INTERVAL seq DAY), IF(seq MOD 2, CONCAT('p', seq, '@courts.example'), NULL),
  UTC_TIMESTAMP() - INTERVAL 40 DAY FROM n;
INSERT INTO deal
  WITH RECURSIVE n (seq) AS (SELECT 1 UNION ALL SELECT seq + 1 FROM n WHERE seq < 90)
  SELECT seq, seq, IF(seq MOD 2, 'N', 'S'), IF(seq MOD 5, 'gold', 'junior'), seq MOD 10 = 0, DATE_ADD('2024-01-10 00:00:00', INTERVAL seq DAY),
  IF(seq MOD 10 = 0, DATE_ADD('2024-02-10 00:00:00', INTERVAL seq DAY), NULL), 49.90 + seq / 100, UTC_TIMESTAMP() - INTERVAL 40 DAY FROM n;
