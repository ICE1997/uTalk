//! 先按整张卡片分类再分页，避免第一页没有匹配项时漏掉更早的待处理任务。

// 群卡按收件人汇总。有成员需要手动处理时优先于仍在进行的传输。
// 只有带 uid 的成员接收文件。没有此类成员时沿用原始附件状态。
pub(super) const TAB: &str = "
    coalesce(
        CASE WHEN m.thread GLOB 'room:*' AND x.details IS NOT NULL THEN (
            SELECT CASE max(
                CASE json_extract(x.details,d.fullkey||'.status')
                    WHEN 'delivered' THEN 1 WHEN 'sent' THEN 1
                    WHEN 'queued' THEN 3 WHEN 'pending' THEN 3
                    WHEN 'failed' THEN 4 WHEN 'changed' THEN 4
                    ELSE CASE
                        WHEN json_extract(x.details,d.fullkey||'.status') NOT IN ('offline','interrupted') THEN 2
                        WHEN json_extract(x.details,d.fullkey||'.individual')
                            AND json_extract(a.data,'$.group_share.durable')
                            AND json_extract(a.data,'$.group_share.auto_until')>unixepoch() THEN 3
                        ELSE 4
                    END
                END
            )
                WHEN 4 THEN 'attention'
                WHEN 3 THEN 'active'
                WHEN 2 THEN ''
                WHEN 1 THEN 'completed'
            END
            FROM json_each(x.details,'$.deliveries') d
            WHERE coalesce(json_extract(x.details,d.fullkey||'.uid'),'')<>''
        ) END,
        CASE
            WHEN json_extract(data,'$.stage')='completed' THEN 'completed'
            WHEN json_extract(data,'$.stage') IN ('transferring','queued') THEN 'active'
            WHEN json_extract(data,'$.stage')='waiting' AND m.status IS NULL THEN 'attention'
            WHEN json_extract(data,'$.outbox_managed') THEN ''
            WHEN m.status IS NOT NULL AND json_extract(data,'$.file.image') AND json_extract(data,'$.done')=0
                AND (json_extract(data,'$.stage') IN ('waiting','expired')
                     OR (json_extract(data,'$.stage')='cancelled' AND json_extract(data,'$.interrupted')))
                AND json_extract(data,'$.image_acknowledged') THEN 'completed'
            WHEN json_extract(data,'$.stage')='waiting' THEN 'active'
            WHEN json_extract(data,'$.stage')='failed' THEN 'attention'
            WHEN json_extract(data,'$.stage')='cancelled' AND json_extract(data,'$.interrupted')
                AND NOT (m.status IS NOT NULL AND json_extract(data,'$.file.image')
                         AND json_extract(data,'$.done')=0 AND coalesce(json_extract(data,'$.classic_document'),'')<>'')
                THEN 'attention'
            ELSE ''
        END
    )=?6";

// 保留原始状态查询语义。内部 live 查询只用于加载所有仍可收到进度事件的记录。
pub(super) const RAW: &str = "
    CASE WHEN json_array_length(x.details,'$.deliveries')>0 THEN EXISTS (
        SELECT 1 FROM json_each(x.details,'$.deliveries') d
        WHERE json_extract(d.value,'$.status')=?6
            OR (?6='failed' AND json_extract(d.value,'$.status')='changed')
            OR (?6='live' AND json_extract(d.value,'$.status') IN ('queued','pending'))
            OR (?6='waiting' AND json_extract(d.value,'$.status')='pending'))
    ELSE
        (?6='live' AND json_extract(data,'$.stage') IN ('queued','waiting','transferring'))
        OR (?6='interrupted' AND (json_extract(data,'$.interrupted')=1 OR
            (json_extract(data,'$.stage')='failed' AND json_extract(data,'$.retained')>0)))
        OR json_extract(data,'$.stage')=?6 OR (?6='failed' AND json_extract(data,'$.stage')='expired')
    END";
