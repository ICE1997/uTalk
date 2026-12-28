//! 先按整张卡片分类再分页，避免第一页没有匹配项时漏掉更早的待处理任务。

// 群卡按收件人汇总。有成员需要手动处理时优先于仍在进行的传输。
// 只有带 uid 的成员接收文件。没有此类成员时沿用原始附件状态。
pub(super) const TAB: &str = "
    coalesce(
        CASE WHEN m.thread GLOB 'room:*' AND x.details IS NOT NULL THEN (
            SELECT CASE max(
                CASE d.status
                    WHEN 'delivered' THEN 1 WHEN 'sent' THEN 1
                    WHEN 'queued' THEN 3 WHEN 'pending' THEN 3
                    WHEN 'failed' THEN 4 WHEN 'changed' THEN 4
                    ELSE CASE
                        WHEN d.status NOT IN ('offline','interrupted') THEN 2
                        WHEN d.individual AND a.durable
                            AND json_extract(a.extra,'$.group_share.auto_until')>unixepoch() THEN 3
                        ELSE 4
                    END
                END
            )
                WHEN 4 THEN 'attention'
                WHEN 3 THEN 'active'
                WHEN 2 THEN ''
                WHEN 1 THEN 'completed'
            END
            FROM message_deliveries d
            WHERE d.message_id=x.id AND coalesce(d.uid,'')<>''
        ) END,
        CASE
            WHEN a.stage='completed' THEN 'completed'
            WHEN a.stage IN ('transferring','queued') THEN 'active'
            WHEN a.stage='waiting' AND m.status IS NULL THEN 'attention'
            WHEN a.outbox_managed THEN ''
            WHEN m.status IS NOT NULL AND a.image AND a.done=0
                AND (a.stage IN ('waiting','expired')
                     OR (a.stage='cancelled' AND a.interrupted))
                AND a.acknowledged THEN 'completed'
            WHEN a.stage='waiting' THEN 'active'
            WHEN a.stage='failed' THEN 'attention'
            WHEN a.stage='cancelled' AND a.interrupted
                AND NOT (m.status IS NOT NULL AND a.image
                         AND a.done=0 AND coalesce(a.classic_document,'')<>'')
                THEN 'attention'
            ELSE ''
        END
    )=?6";

// 保留原始状态查询语义。内部 live 查询只用于加载所有仍可收到进度事件的记录。
pub(super) const RAW: &str = "
    CASE WHEN EXISTS(SELECT 1 FROM message_deliveries d WHERE d.message_id=x.id) THEN EXISTS (
        SELECT 1 FROM message_deliveries d
        WHERE d.message_id=x.id AND (d.status=?6
            OR (?6='failed' AND d.status='changed')
            OR (?6='live' AND d.status IN ('queued','pending'))
            OR (?6='waiting' AND d.status='pending')))
    ELSE
        (?6='live' AND a.stage IN ('queued','waiting','transferring'))
        OR (?6='interrupted' AND (a.interrupted OR
            (a.stage='failed' AND a.retained>0)))
        OR a.stage=?6 OR (?6='failed' AND a.stage='expired')
    END";
